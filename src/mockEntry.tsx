import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import settings from "./mock_settings.json";

const label = location.hash.includes("preference") ? "preference" : "clipboard";
mockWindows(label);
const now = new Date().toISOString();
const base = {
  groupId: null, sourceAppId: null, contentHash: "h", searchText: null, summary: null,
  fileTypes: null, size: 100, width: null, height: null, useCount: 0, isFavorite: false,
  isPinned: false, isSensitive: false, platform: "windows", note: null, createdAt: now, updatedAt: now,
  availableActions: ["paste", "copy", "delete"],
};
const rawItems = [
  { ...base, id: "1", kind: "text", subKind: null, content: "会议纪要：周一 10:00 产品评审，地点 3 楼大会议室", displayCreatedAt: "21:58", sourceAppName: "微信" },
  { ...base, id: "2", kind: "text", subKind: "url", content: "https://github.com/EcoPasteHub/EcoPaste", displayCreatedAt: "21:55", sourceAppName: "Chrome" },
  { ...base, id: "3", kind: "image", subKind: null, content: "img", width: 640, height: 360, imageThumbnailPath: "C:/x.png", displayCreatedAt: "21:50", sourceAppName: "Snipaste" },
  { ...base, id: "4", kind: "text", subKind: null, content: "张经理您好：\n附件是本周的报价单，请查收。\n如有问题随时联系。", displayCreatedAt: "21:41", sourceAppName: "Outlook" },
  { ...base, id: "5", kind: "text", subKind: null, content: "订单号 20261205-88341", displayCreatedAt: "20:12", sourceAppName: "Excel" },
  { ...base, id: "6", kind: "text", subKind: null, content: "收货地址：上海市浦东新区世纪大道 100 号", displayCreatedAt: "12-04 18:30", sourceAppName: "微信" },
];
const items = rawItems.map((it: any) => ({ ...it, summary: it.kind === "text" ? it.content : null }));
(window as any).__calls = [];
const SHOT_W = 1456, SHOT_H = 819;
const shotPixels = (() => {
  const c = document.createElement("canvas"); c.width = SHOT_W; c.height = SHOT_H;
  const g = c.getContext("2d")!;
  const img = (window as any).__shotImg as HTMLImageElement | undefined;
  if (img) g.drawImage(img, 0, 0, SHOT_W, SHOT_H); else { g.fillStyle = "#6af"; g.fillRect(0,0,SHOT_W,SHOT_H); }
  return g.getImageData(0, 0, SHOT_W, SHOT_H).data.buffer;
});
mockIPC(function (cmd) {
  if (cmd === "desktop_clock_backdrop") return "data:image/png;base64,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";
  if (cmd === "screenshot_info") return { width: SHOT_W, height: SHOT_H, windows: [{ x: 142, y: 138, w: 1084, h: 568 }, { x: 515, y: 182, w: 426, h: 418 }] };
  if (cmd === "screenshot_pixels") return shotPixels();
  if (cmd === "screenshot_show" || cmd === "screenshot_cancel") return null;
  if (cmd === "screenshot_finish") { (window as any).__finish = Array.from(arguments[1] as Uint8Array); return null; }
  (window as any).__calls.push(cmd);
  if (cmd === "get_settings") return settings;
  if (cmd === "list_clipboard_items") return { list: items, total: items.length, hasMore: false };
  if (cmd === "list_clipboard_groups") return [];
  if (cmd === "plugin:app|name") return "Winplus";
  if (cmd === "plugin:app|version") return "1.0.0";
  if (cmd === "plugin:window|theme") return "light";
  return null;
});
(window as any).__TAURI_INTERNALS__.convertFileSrc = () => "/mock_img.png";
import("./main");
