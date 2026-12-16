// 终端二维码 + PNG 输出：node make-qr.mjs "<链接>" [输出.png]
// 依赖: npm install qrcode
import QRCode from "qrcode";
import { writeFileSync } from "node:fs";
const link = process.argv[2];
if (!link) { console.error('usage: node make-qr.mjs "<link>" [out.png]'); process.exit(1); }
const out = process.argv[3];
if (out) {
  await QRCode.toFile(out, link, { width: 640, margin: 2, color: { dark: "#0b0d13", light: "#ffffff" } });
  console.log("PNG 已保存:", out);
}
console.log(await QRCode.toString(link, { type: "terminal", small: true }));
