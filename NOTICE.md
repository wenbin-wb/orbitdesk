# Third-Party Notices

OrbitDesk 的原创源代码与文档采用 MIT License 发布，版权归 wenbin-wb 所有。

本项目在开发或分发时使用以下第三方组件：

| 组件 | 版本 / 位置 | 许可证 | 说明 |
|---|---|---|---|
| Electron | `44.11.5`（开发依赖与桌面运行时） | MIT | 桌面应用容器；构建产物包含 Electron 运行时 |
| @electron/packager | `20.3.1`（开发依赖） | BSD-2-Clause | 跨平台打包工具，不随应用运行时分发 |
| Chromium | 随 Electron 分发 | BSD-style 及第三方许可证 | Electron 内置浏览器引擎，完整许可见 Electron 发行包 |
| Node.js | 随 Electron 分发 | MIT | Electron 内置 JavaScript 运行时 |
| xterm.js | `src/renderer/vendor/xterm/` | MIT | 终端渲染组件 |
| xterm-addon-fit | `src/renderer/vendor/xterm/` | MIT | 终端自适应尺寸插件 |
| pdfjs-dist | `3.11.174`，`src/renderer/vendor/pdfjs/` | Apache-2.0 | PDF 页面渲染与文本提取 |
| PDF.js CMap 数据 | `src/renderer/vendor/pdfjs/cmaps/` | Adobe BSD-style | 中文/日文/韩文 CMap 映射数据 |
| PDF.js 标准字体 | `src/renderer/vendor/pdfjs/standard_fonts/` | SIL OFL 1.1 / Foxit BSD-style | PDF 预览字体与对应许可证 |

## 许可证文本位置

- xterm.js：`src/renderer/vendor/xterm/LICENSE-xterm.txt`
- xterm-addon-fit：`src/renderer/vendor/xterm/LICENSE-addon-fit.txt`
- pdfjs-dist：`src/renderer/vendor/pdfjs/LICENSE`
- PDF.js CMap：`src/renderer/vendor/pdfjs/cmaps/LICENSE`
- PDF.js 标准字体：`src/renderer/vendor/pdfjs/standard_fonts/LICENSE_FOXIT`、`LICENSE_LIBERATION`
- Electron：<https://github.com/electron/electron/blob/main/LICENSE>
- Chromium：<https://www.chromium.org/chromium-os/licenses/>

OrbitDesk 与上述第三方项目的维护者不存在隶属、赞助或背书关系。各第三方组件仍受其各自许可证约束。
