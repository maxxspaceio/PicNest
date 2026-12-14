import { describe, expect, it } from "vitest";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import Logo from "./Logo";

// 回归：logo 曾用 <img src={logo.svg}>，Vite 把小 SVG 内联成 data: URI，
// 被 Tauri CSP img-src（未放行 data:）拦截，生产包显示破图。
// 内联 SVG 组件不走 img-src，必须保持这种渲染方式。
describe("Logo", () => {
  it("renders inline SVG, not an img/data URI", () => {
    const html = renderToStaticMarkup(React.createElement(Logo));
    expect(html).toContain("<svg");
    expect(html).toContain("#4F46E5");
    expect(html).not.toContain("<img");
    expect(html).not.toContain("data:");
  });
});
