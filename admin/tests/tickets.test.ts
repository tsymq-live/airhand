import assert from "node:assert/strict";
import { test } from "node:test";
import { ApiRequestError, api, buildQueryString } from "../src/lib/api.ts";
import { apiErrorMessage } from "../src/lib/i18n.ts";
import { en } from "../src/locales/en.ts";
import { zh } from "../src/locales/zh.ts";

test("ticket query parameters and attachment URLs encode safely", () => {
  const qs = buildQueryString({
    status: "waiting_user",
    category: "display_input",
    priority: "urgent",
    unreadOnly: "1",
    q: "  latency / fps  ",
    limit: 20,
    offset: 40,
  });
  const parsed = new URLSearchParams(qs.slice(1));
  assert.equal(parsed.get("status"), "waiting_user");
  assert.equal(parsed.get("category"), "display_input");
  assert.equal(parsed.get("priority"), "urgent");
  assert.equal(parsed.get("unreadOnly"), "1");
  assert.equal(parsed.get("q"), "latency / fps");
  assert.equal(parsed.get("limit"), "20");
  assert.equal(parsed.get("offset"), "40");

  assert.equal(
    api.userTicketAttachmentUrl("tk/1", "att?a=1"),
    "/api/tickets/tk%2F1/attachments/att%3Fa%3D1",
  );
  assert.equal(
    api.adminTicketAttachmentUrl("tk#2", "att 3"),
    "/api/admin/tickets/tk%232/attachments/att%203",
  );
});

test("ticket backend error codes resolve to localized messages in zh and en", () => {
  const codes = [
    "invalid_ticket_subject",
    "invalid_ticket_body",
    "invalid_ticket_category",
    "invalid_ticket_status",
    "invalid_ticket_priority",
    "ticket_closed",
    "ticket_limit_reached",
    "unsupported_attachment_type",
    "attachment_too_large",
    "too_many_attachments",
    "invalid_attachment",
    "diagnostics_too_large",
    "not_found",
  ] as const;

  for (const code of codes) {
    const err = new ApiRequestError(400, code, `raw:${code}`);
    const zhMsg = apiErrorMessage(err, zh);
    const enMsg = apiErrorMessage(err, en);
    assert.ok(!zhMsg.includes(`raw:${code}`), `Missing zh error mapping for ${code}`);
    assert.ok(!enMsg.includes(`raw:${code}`), `Missing en error mapping for ${code}`);
  }
});
