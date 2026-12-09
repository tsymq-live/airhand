#!/usr/bin/env bash
set -euo pipefail

BUNDLE_ID="app.airhandplus.client"
DEFAULT_DAYS="7300"
DEFAULT_CN="Airhand Plus Code Signing"
_CLEANUP_WORK=""
_CLEANUP_P12=""

cleanup_temp() {
  if [ -n "${_CLEANUP_WORK:-}" ]; then
    rm -rf "$_CLEANUP_WORK"
  fi
  if [ -n "${_CLEANUP_P12:-}" ]; then
    rm -f "$_CLEANUP_P12"
  fi
}
trap cleanup_temp EXIT

usage() {
  cat >&2 <<'EOF'
Usage:
  macos-signing.sh new <out.p12> [days=7300] [cn="Airhand Plus Code Signing"]
  macos-signing.sh setup-ci
  macos-signing.sh verify <app_path> <mode> [notarized=false]
  macos-signing.sh notarize-dmg <dmg_path>
  macos-signing.sh cleanup
EOF
}

decode_b64() {
  local raw="$1"
  local out="$2"
  local cleaned
  cleaned="$(printf '%s' "$raw" | tr -d ' \t\r\n')"
  if [ "$(uname -s)" = "Darwin" ]; then
    printf '%s' "$cleaned" | /usr/bin/base64 -D -o "$out"
  else
    printf '%s' "$cleaned" | base64 -d > "$out"
  fi
}

encode_b64() {
  local src="$1"
  if [ "$(uname -s)" = "Darwin" ]; then
    /usr/bin/base64 -i "$src" | tr -d '\r\n'
  else
    base64 -w0 "$src"
  fi
}

cmd_new() {
  local out="${1:-}"
  local days="${2:-$DEFAULT_DAYS}"
  local cn="${3:-$DEFAULT_CN}"

  if [ -z "$out" ]; then
    echo "error: missing output .p12 file path" >&2
    usage
    exit 2
  fi
  if [ -z "${MACOS_CERTIFICATE_PASSWORD:-}" ]; then
    echo "error: MACOS_CERTIFICATE_PASSWORD environment variable must be set and non-empty" >&2
    exit 1
  fi
  if ! [[ "$days" =~ ^[0-9]+$ ]] || [ "$days" -le 0 ]; then
    echo "error: days must be a positive integer, got '$days'" >&2
    exit 2
  fi

  umask 077
  local work
  work="$(mktemp -d)"
  _CLEANUP_WORK="$work"

  cat > "$work/cert.cnf" <<EOF
[req]
distinguished_name = subject
x509_extensions = codesigning
prompt = no
utf8 = yes
string_mask = utf8only

[subject]
CN = $cn
O = Airhand Plus

[codesigning]
basicConstraints = critical, CA:false
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
subjectKeyIdentifier = hash
EOF

  openssl req -x509 -newkey rsa:3072 -sha256 -nodes -days "$days" \
    -config "$work/cert.cnf" \
    -keyout "$work/key.pem" \
    -out "$work/cert.pem" 2>/dev/null

  openssl pkcs12 -export \
    -inkey "$work/key.pem" \
    -in "$work/cert.pem" \
    -name "$cn" \
    -keypbe PBE-SHA1-3DES \
    -certpbe PBE-SHA1-3DES \
    -macalg sha1 \
    -passout env:MACOS_CERTIFICATE_PASSWORD \
    -out "$out"

  chmod 600 "$out"

  local subj enddate fp_raw fp_lower b64_preview
  subj="$(openssl x509 -in "$work/cert.pem" -noout -subject -nameopt utf8)"
  enddate="$(openssl x509 -in "$work/cert.pem" -noout -enddate)"
  fp_raw="$(openssl x509 -in "$work/cert.pem" -noout -fingerprint -sha1)"
  fp_lower="$(printf '%s' "${fp_raw#*=}" | tr -d ':' | tr '[:upper:]' '[:lower:]')"
  b64_preview="$(encode_b64 "$out" | wc -c | tr -d ' ')"

  echo "Created self-signed macOS code-signing certificate: $out"
  echo "  $subj"
  echo "  $enddate"
  echo "  $fp_raw"
  echo "  Expected Designated Requirement:"
  echo "    identifier \"$BUNDLE_ID\" and certificate root = H\"$fp_lower\""
  echo ""
  echo "Next steps (GitHub repository secrets):"
  echo "  1. Back up $out and its password in an offline password manager (do NOT commit .p12 to git)."
  echo "  2. Upload secrets using gh CLI (or GitHub Settings -> Secrets and variables -> Actions):"
  if [ "$(uname -s)" = "Darwin" ]; then
    echo "     base64 -i \"$out\" | tr -d '\\n' | gh secret set MACOS_CERTIFICATE"
  else
    echo "     base64 -w0 \"$out\" | gh secret set MACOS_CERTIFICATE"
  fi
  echo "     printf '%s' \"\$MACOS_CERTIFICATE_PASSWORD\" | gh secret set MACOS_CERTIFICATE_PASSWORD"
  echo "  (Encoded base64 size: ${b64_preview} bytes)"
}

import_p12() {
  local p12_path="$1"
  local p12_password="$2"
  local mode="$3"
  local preferred_identity="${4:-}"

  local runner_temp="${RUNNER_TEMP:-${TMPDIR:-/tmp}}"
  local keychain="$runner_temp/airhand-macos-signing.keychain-db"
  local kc_pass
  kc_pass="$(openssl rand -hex 16)"

  if [ -e "$keychain" ]; then
    security delete-keychain "$keychain" >/dev/null 2>&1 || rm -f "$keychain"
  fi

  security create-keychain -p "$kc_pass" "$keychain"
  security set-keychain-settings -lut 21600 "$keychain"
  security unlock-keychain -p "$kc_pass" "$keychain"
  security import "$p12_path" -k "$keychain" -f pkcs12 -P "$p12_password" \
    -T /usr/bin/codesign -T /usr/bin/pkgbuild -T /usr/bin/productbuild
  security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$kc_pass" "$keychain" >/dev/null

  local search=()
  local line trimmed
  while IFS= read -r line; do
    trimmed="$(printf '%s' "$line" | sed -e 's/^[[:space:]]*//' -e 's/[[:space:]]*$//' -e 's/^"//' -e 's/"$//')"
    if [ -n "$trimmed" ] && [ "$trimmed" != "$keychain" ]; then
      search+=("$trimmed")
    fi
  done < <(security list-keychains -d user)

  if [ "${#search[@]}" -gt 0 ]; then
    security list-keychains -d user -s "$keychain" "${search[@]}"
  else
    security list-keychains -d user -s "$keychain"
  fi

  # Do NOT pass -v: untrusted self-signed certificates show CSSMERR_TP_NOT_TRUSTED and -v hides them.
  local identities
  identities="$(security find-identity -p codesigning "$keychain" || true)"
  echo "Signing identities in temporary keychain:"
  printf '%s\n' "$identities"

  local sha1=""
  if [ -n "$preferred_identity" ]; then
    sha1="$(printf '%s\n' "$identities" | awk -v pref="$preferred_identity" '
      /^[[:space:]]*[0-9]+\)/ && index(tolower($0), tolower(pref)) > 0 { print $2; exit }
    ')"
    if [ -z "$sha1" ]; then
      echo "::error::Preferred signing identity '$preferred_identity' was not found in the imported certificate" >&2
      exit 1
    fi
  elif [ "$mode" = "developer-id" ]; then
    sha1="$(printf '%s\n' "$identities" | awk '
      /^[[:space:]]*[0-9]+\)/ && index($0, "Developer ID Application:") > 0 { print $2; exit }
    ')"
    if [ -z "$sha1" ]; then
      sha1="$(printf '%s\n' "$identities" | awk '/^[[:space:]]*1\)/ { print $2; exit }')"
    fi
  else
    sha1="$(printf '%s\n' "$identities" | awk '/^[[:space:]]*1\)/ { print $2; exit }')"
  fi

  if ! [[ "$sha1" =~ ^[0-9A-Fa-f]{40}$ ]]; then
    echo "::error::No usable code signing identity found in imported certificate ($mode)" >&2
    exit 1
  fi

  IMPORTED_KEYCHAIN="$keychain"
  IMPORTED_SHA1="$sha1"
}

extract_team_id_from_keychain() {
  local keychain="$1"
  local pem_file="$2"
  security find-certificate -p -a "$keychain" > "$pem_file" 2>/dev/null || return 0
  awk -v out_dir="$(dirname "$pem_file")" '
    /-----BEGIN CERTIFICATE-----/ { in_cert=1; idx++; f=sprintf("%s/cert-%d.pem", out_dir, idx) }
    in_cert { print > f }
    /-----END CERTIFICATE-----/ { close(f); in_cert=0 }
  ' "$pem_file"

  local fallback_ou=""
  local cert subj ou
  for cert in "$(dirname "$pem_file")"/cert-*.pem; do
    [ -f "$cert" ] || continue
    subj="$(openssl x509 -in "$cert" -noout -subject -nameopt RFC2253 2>/dev/null || true)"
    ou="$(printf '%s\n' "$subj" | sed -n 's/.*OU=\([^,]*\).*/\1/p' | head -n 1)"
    if printf '%s' "$subj" | grep -q 'Developer ID Application:' && [ -n "$ou" ]; then
      printf '%s' "$ou"
      return 0
    fi
    if [ -z "$fallback_ou" ] && [ -n "$ou" ]; then
      fallback_ou="$ou"
    fi
  done
  printf '%s' "$fallback_ou"
}

strip_crlf() {
  printf '%s' "$1" | tr -d '\r\n'
}

cmd_setup_ci() {
  local github_env="${GITHUB_ENV:?GITHUB_ENV must be set}"
  local runner_temp="${RUNNER_TEMP:?RUNNER_TEMP must be set}"

  local apple_cert="${APPLE_CERTIFICATE:-}"
  local apple_pass="${APPLE_CERTIFICATE_PASSWORD:-}"
  local apple_pref
  apple_pref="$(strip_crlf "${APPLE_SIGNING_IDENTITY_INPUT:-}")"
  local apple_team
  apple_team="$(strip_crlf "${APPLE_TEAM_ID_INPUT:-}")"

  local api_key
  api_key="$(strip_crlf "${APPLE_API_KEY_INPUT:-}")"
  local api_issuer
  api_issuer="$(strip_crlf "${APPLE_API_ISSUER_INPUT:-}")"
  local api_p8="${APPLE_API_PRIVATE_KEY_INPUT:-}"

  local apple_id
  apple_id="$(strip_crlf "${APPLE_ID_INPUT:-}")"
  local apple_password
  apple_password="$(strip_crlf "${APPLE_PASSWORD_INPUT:-}")"

  local macos_cert="${MACOS_CERTIFICATE:-}"
  local macos_pass="${MACOS_CERTIFICATE_PASSWORD:-}"

  if { [ -n "$apple_cert" ] && [ -z "$apple_pass" ]; } || { [ -z "$apple_cert" ] && [ -n "$apple_pass" ]; }; then
    echo "::error::APPLE_CERTIFICATE and APPLE_CERTIFICATE_PASSWORD must both be set when configuring Developer ID signing" >&2
    exit 1
  fi
  if { [ -n "$macos_cert" ] && [ -z "$macos_pass" ]; } || { [ -z "$macos_cert" ] && [ -n "$macos_pass" ]; }; then
    echo "::error::MACOS_CERTIFICATE and MACOS_CERTIFICATE_PASSWORD must both be set when configuring self-signed macOS signing" >&2
    exit 1
  fi

  umask 077
  local p12_path="$runner_temp/airhand-signing.p12"
  _CLEANUP_P12="$p12_path"

  if [ -n "$apple_cert" ] && [ -n "$apple_pass" ]; then
    decode_b64 "$apple_cert" "$p12_path"
    chmod 600 "$p12_path"
    import_p12 "$p12_path" "$apple_pass" "developer-id" "$apple_pref"
    rm -f "$p12_path"

    local team_id="$apple_team"
    if [ -z "$team_id" ]; then
      local cert_work
      cert_work="$(mktemp -d)"
      _CLEANUP_WORK="$cert_work"
      team_id="$(extract_team_id_from_keychain "$IMPORTED_KEYCHAIN" "$cert_work/certs.pem")"
      rm -rf "$cert_work"
      _CLEANUP_WORK=""
    fi
    if [ -n "$team_id" ] && [[ "$team_id" =~ ^[A-Za-z0-9]+$ ]]; then
      echo "AIRHAND_APPLE_TEAM_ID=$team_id" >> "$github_env"
    fi

    if [ -n "$api_key" ] || [ -n "$api_issuer" ] || [ -n "$api_p8" ]; then
      if [ -z "$api_key" ] || [ -z "$api_issuer" ] || [ -z "$api_p8" ]; then
        echo "::error::APPLE_API_KEY, APPLE_API_ISSUER, and APPLE_API_PRIVATE_KEY must all be set for App Store Connect API notarization" >&2
        exit 1
      fi
      local p8_path="$runner_temp/AuthKey_${api_key}.p8"
      if printf '%s' "$api_p8" | grep -q "BEGIN PRIVATE KEY"; then
        printf '%s\n' "$api_p8" > "$p8_path"
      else
        decode_b64 "$api_p8" "$p8_path"
      fi
      chmod 600 "$p8_path"
      {
        echo "APPLE_API_KEY=$api_key"
        echo "APPLE_API_ISSUER=$api_issuer"
        echo "APPLE_API_KEY_PATH=$p8_path"
        echo "MACOS_NOTARIZE=true"
        echo "MACOS_NOTARY_AUTH=api-key"
      } >> "$github_env"
    elif [ -n "$apple_id" ] || [ -n "$apple_password" ]; then
      if [ -z "$apple_id" ] || [ -z "$apple_password" ] || [ -z "$team_id" ]; then
        echo "::error::APPLE_ID, APPLE_PASSWORD, and APPLE_TEAM_ID (or certificate OU) are all required for Apple ID notarization" >&2
        exit 1
      fi
      {
        echo "APPLE_ID=$apple_id"
        echo "APPLE_PASSWORD=$apple_password"
        echo "APPLE_TEAM_ID=$team_id"
        echo "MACOS_NOTARIZE=true"
        echo "MACOS_NOTARY_AUTH=apple-id"
      } >> "$github_env"
    else
      echo "::warning::Developer ID signing is active without notarization credentials; set APPLE_API_KEY/APPLE_API_ISSUER/APPLE_API_PRIVATE_KEY or APPLE_ID/APPLE_PASSWORD to notarize builds."
      {
        echo "MACOS_NOTARIZE=false"
        echo "MACOS_NOTARY_AUTH=none"
      } >> "$github_env"
    fi

    {
      echo "APPLE_SIGNING_IDENTITY=$IMPORTED_SHA1"
      echo "MACOS_SIGNING_MODE=developer-id"
      echo "AIRHAND_MACOS_KEYCHAIN=$IMPORTED_KEYCHAIN"
    } >> "$github_env"
    echo "Configured macOS CI signing mode: developer-id (identity=$IMPORTED_SHA1)"
  elif [ -n "$macos_cert" ] && [ -n "$macos_pass" ]; then
    decode_b64 "$macos_cert" "$p12_path"
    chmod 600 "$p12_path"
    import_p12 "$p12_path" "$macos_pass" "self-signed" ""
    rm -f "$p12_path"

    {
      echo "APPLE_SIGNING_IDENTITY=$IMPORTED_SHA1"
      echo "MACOS_SIGNING_MODE=self-signed"
      echo "MACOS_NOTARIZE=false"
      echo "MACOS_NOTARY_AUTH=none"
      echo "AIRHAND_MACOS_KEYCHAIN=$IMPORTED_KEYCHAIN"
    } >> "$github_env"
    echo "Configured macOS CI signing mode: self-signed (identity=$IMPORTED_SHA1)"
  else
    echo "::warning::Neither APPLE_CERTIFICATE nor MACOS_CERTIFICATE secret is set: macOS builds are ad-hoc signed and users will need to re-grant privacy permissions after every update (see docs/building.md#macos-notes)."
    {
      echo "MACOS_SIGNING_MODE=ad-hoc"
      echo "MACOS_NOTARIZE=false"
      echo "MACOS_NOTARY_AUTH=none"
    } >> "$github_env"
  fi
}

cmd_verify() {
  local app_path="${1:-}"
  local mode="${2:-}"
  local notarized="${3:-false}"

  if [ -z "$app_path" ] || [ -z "$mode" ]; then
    usage
    exit 2
  fi
  if [ ! -d "$app_path" ]; then
    echo "::error::App bundle not found: $app_path" >&2
    exit 1
  fi

  codesign --verify --deep --strict --verbose=2 "$app_path"

  local info req ent
  info="$(codesign -dv --verbose=2 "$app_path" 2>&1)"
  printf '%s\n' "$info"

  req="$(codesign -d -r- "$app_path" 2>&1 | sed -n 's/^[#[:space:]]*designated => //p' | head -n 1)"
  echo "Designated requirement: $req"
  if [ -z "$req" ]; then
    echo "::error::Missing designated requirement on $app_path" >&2
    exit 1
  fi

  ent="$(codesign -d --entitlements - --xml "$app_path" 2>/dev/null || codesign -d --entitlements :- "$app_path" 2>/dev/null || true)"
  if ! printf '%s' "$ent" | grep -q 'com\.apple\.security\.device\.audio-input'; then
    echo "::error::App bundle $app_path is missing com.apple.security.device.audio-input entitlement" >&2
    exit 1
  fi

  case "$mode" in
    ad-hoc)
      ;;
    self-signed)
      if ! printf '%s' "$req" | grep -Fq "identifier \"$BUNDLE_ID\""; then
        echo "::error::Self-signed DR missing bundle identifier \"$BUNDLE_ID\": $req" >&2
        exit 1
      fi
      if ! printf '%s' "$req" | grep -Eq 'certificate (leaf|root) = H"[0-9a-fA-F]{40}"'; then
        echo "::error::Self-signed DR missing pinned certificate hash: $req" >&2
        exit 1
      fi
      if [ -n "${APPLE_SIGNING_IDENTITY:-}" ]; then
        local expected_fp
        expected_fp="$(printf '%s' "$APPLE_SIGNING_IDENTITY" | tr '[:upper:]' '[:lower:]')"
        if ! printf '%s' "$req" | grep -Fq "H\"$expected_fp\""; then
          echo "::error::Self-signed DR certificate hash does not match signing identity ($expected_fp): $req" >&2
          exit 1
        fi
      fi
      if printf '%s' "$req" | grep -Fq 'cdhash'; then
        echo "::error::Self-signed build unexpectedly fell back to cdhash DR: $req" >&2
        exit 1
      fi
      ;;
    developer-id)
      if ! printf '%s' "$req" | grep -Fq "identifier \"$BUNDLE_ID\""; then
        echo "::error::Developer ID DR missing bundle identifier \"$BUNDLE_ID\": $req" >&2
        exit 1
      fi
      if ! printf '%s' "$req" | grep -Fq 'anchor apple generic'; then
        echo "::error::Developer ID DR missing 'anchor apple generic': $req" >&2
        exit 1
      fi
      if printf '%s' "$req" | grep -Fq 'cdhash'; then
        echo "::error::Developer ID build unexpectedly fell back to cdhash DR: $req" >&2
        exit 1
      fi
      local team_line
      team_line="$(printf '%s\n' "$info" | awk -F= '/^TeamIdentifier=/{print $2; exit}')"
      if [ -z "$team_line" ] || [ "$team_line" = "not set" ]; then
        echo "::error::Developer ID signature has missing TeamIdentifier" >&2
        exit 1
      fi
      if [ "$notarized" = "true" ]; then
        xcrun stapler validate "$app_path"
      fi
      ;;
    *)
      echo "::error::Unknown signing mode '$mode'" >&2
      exit 2
      ;;
  esac
}

cmd_notarize_dmg() {
  local dmg_path="${1:-}"
  if [ -z "$dmg_path" ] || [ ! -f "$dmg_path" ]; then
    echo "::error::DMG file not found: $dmg_path" >&2
    exit 1
  fi

  codesign --force --timestamp -s "${APPLE_SIGNING_IDENTITY:?APPLE_SIGNING_IDENTITY is required}" "$dmg_path"

  local auth_args=()
  case "${MACOS_NOTARY_AUTH:-none}" in
    api-key)
      auth_args=(
        --key-id "${APPLE_API_KEY:?}"
        --issuer "${APPLE_API_ISSUER:?}"
        --key "${APPLE_API_KEY_PATH:?}"
      )
      ;;
    apple-id)
      auth_args=(
        --apple-id "${APPLE_ID:?}"
        --password "${APPLE_PASSWORD:?}"
        --team-id "${APPLE_TEAM_ID:?}"
      )
      ;;
    *)
      echo "::error::MACOS_NOTARY_AUTH is '${MACOS_NOTARY_AUTH:-none}', cannot notarize DMG" >&2
      exit 1
      ;;
  esac

  xcrun notarytool submit "$dmg_path" "${auth_args[@]}" --wait
  xcrun stapler staple "$dmg_path"
  xcrun stapler validate "$dmg_path"
}

cmd_cleanup() {
  if [ -n "${AIRHAND_MACOS_KEYCHAIN:-}" ] && [ -e "$AIRHAND_MACOS_KEYCHAIN" ]; then
    security delete-keychain "$AIRHAND_MACOS_KEYCHAIN" >/dev/null 2>&1 || rm -f "$AIRHAND_MACOS_KEYCHAIN"
  fi
  if [ -n "${RUNNER_TEMP:-}" ]; then
    rm -f "$RUNNER_TEMP/airhand-signing.p12"
  fi
  if [ -n "${APPLE_API_KEY_PATH:-}" ] && [ -f "$APPLE_API_KEY_PATH" ]; then
    rm -f "$APPLE_API_KEY_PATH"
  fi
}

case "${1:-}" in
  new)
    shift
    cmd_new "$@"
    ;;
  setup-ci)
    shift
    cmd_setup_ci "$@"
    ;;
  verify)
    shift
    cmd_verify "$@"
    ;;
  notarize-dmg)
    shift
    cmd_notarize_dmg "$@"
    ;;
  cleanup)
    shift
    cmd_cleanup "$@"
    ;;
  *)
    usage
    exit 2
    ;;
esac
