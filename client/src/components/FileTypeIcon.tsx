import type { ReactNode } from "react";

const types = new Map<string, { color: string; glyph: ReactNode }>();
function register(extensions: string, color: string, glyph: ReactNode) {
  for (const ext of extensions.split(" ")) types.set(ext, { color, glyph });
}

const lines = <path d="M7 10h6M7 14h10M7 18h7" />;
const picture = (
  <>
    <circle cx="9" cy="11" r="1.4" fill="white" stroke="none" />
    <path d="m5.5 18 4-4 2.5 2 3.5-4 3 4" />
  </>
);
const music = (
  <>
    <path d="M10 17v-6l7-2v6" />
    <ellipse cx="8.5" cy="17" rx="1.8" ry="1.3" />
    <ellipse cx="15.5" cy="15" rx="1.8" ry="1.3" />
  </>
);
const play = <path d="M9 9v10l8-5z" fill="white" stroke="none" />;
register("doc docx docm dot dotx odt wps rtf", "#2866c8", <path d="m6.5 10 2.7 8 2.8-6 2.8 6 2.7-8" />);
register("xls xlsx xlsm xlsb ods csv tsv et numbers", "#168357", <path d="M7 10h10v8H7zM7 14h10M11 10v8" />);
register("ppt pptx pptm odp dps key", "#d85a28", <path d="M7 10h10v6H7zM12 16v3m-3 0h6" />);
register("pdf", "#dc393f", <path d="M6 18q6-4 7-10c-2-3-4 4 4 8 4-2-6-4-11 2Z" strokeWidth="1.5" />);
register("txt text md mdx markdown log ini conf cfg pages", "#607d98", lines);
register("jpg jpeg jpe png gif bmp webp avif tif tiff heic heif svg ico raw dng psd ai", "#168dca", picture);
register("mp4 mov mkv avi mpg mpeg webm m4v flv wmv 3gp", "#8054cf", play);
register("mp3 wav flac aac m4a wma ogg opus aiff mid midi", "#d34783", music);
register(
  "zip rar 7z tar gz tgz bz2 xz lz lzma zst cab jar",
  "#b47517",
  <path d="M10 3h2m-4 3h2m0 3h2m-4 3h2m-2 3h4v3H8z" />,
);
register(
  "js jsx ts tsx vue html htm css scss json xml yaml yml toml py rs go java c cpp h hpp cs php rb swift kt sh bat cmd ps1 sql",
  "#087f89",
  <path d="m9 11-3 3 3 3m6-6 3 3-3 3m-2-7-2 8" />,
);
register("exe msi msix apk app pkg dmg deb rpm appx ipa", "#4360ad", <path d="M7 10h10v8H7zM7 13h10" />);
register(
  "iso img vhd vhdx vmdk",
  "#63748f",
  <>
    <circle cx="12" cy="14" r="5" />
    <circle cx="12" cy="14" r="1" />
  </>,
);
register("ttf otf woff woff2", "#655378", <path d="M7 18l5-9 5 9M9 15h6" />);

const folders = new Map<string, ReactNode>([
  ["desktop", <path d="M6.5 10h11v6h-11zM12 16v2m-3 0h6" />],
  ["documents", lines],
  ["downloads", <path d="M12 9v7m-4-4 4 4 4-4m-9 7h10" />],
  ["pictures", picture],
  ["music", music],
  ["videos", play],
]);
for (const [key, names] of Object.entries({
  desktop: ["桌面"],
  documents: ["文档", "我的文档"],
  downloads: ["下载", "download"],
  pictures: ["图片", "照片", "photos"],
  music: ["音乐"],
  videos: ["视频", "影片", "movies"],
}))
  for (const name of names) folders.set(name, folders.get(key));

export const isShortcutFolder = (name: string) => folders.has(name.toLowerCase());

export function fileExtension(name: string) {
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(dot + 1).toLowerCase() : "";
}

export function FileTypeIcon({ name, folder, size = 18 }: { name: string; folder: boolean; size?: number }) {
  const type = folder ? undefined : types.get(fileExtension(name));
  const badge = folder ? folders.get(name.toLowerCase()) : undefined;
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true" style={{ flexShrink: 0 }}>
      {folder ? (
        <>
          <path fill={badge ? "#0e74aa" : "#d38a19"} d="M1 6q0-2 2-2h6l2 2h10q2 0 2 2v10q0 2-2 2H3q-2 0-2-2z" />
          <rect x="1" y="8" width="22" height="13" rx="2" fill={badge ? "#25a7df" : "#f9bb45"} />
        </>
      ) : (
        <>
          <path fill={type?.color ?? "#8292a3"} d="M5 1h9l7 7v13q0 2-2 2H5q-2 0-2-2V3q0-2 2-2" />
          <path fill="#fff" opacity=".52" d="M14 1v5q0 2 2 2h5z" />
        </>
      )}
      <g fill="none" stroke="white" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
        {folder ? badge : (type?.glyph ?? lines)}
      </g>
    </svg>
  );
}
