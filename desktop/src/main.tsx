import ReactDOM from "react-dom/client";
import { App } from "./App";
import { NoticeApp } from "./NoticeApp";
import { ConfirmProvider } from "./components/common";
import "./styles.css";
import { applyAppearance } from "./lib/appearance";
import { applyZoom, syncZoom } from "./lib/zoom";

const isNotice = new URLSearchParams(location.search).has("notice");
// 首次渲染前应用外观和缩放，避免先闪一下默认样式。
applyAppearance();
applyZoom();
if (isNotice) window.addEventListener("storage", syncZoom);

ReactDOM.createRoot(document.getElementById("root")!).render(
  isNotice ? <ConfirmProvider><NoticeApp /></ConfirmProvider> : <App />,
);
