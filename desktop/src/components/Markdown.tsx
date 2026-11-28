import { memo, useMemo, type ReactNode } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { ExternalLink } from "lucide-react";
import { request } from "@/lib/api";
import { useJob } from "@/components/common";

const REMARK_PLUGINS = [remarkGfm];

export const Markdown = memo(function Markdown({
  children,
}: {
  children: string;
}) {
  const { run } = useJob();
  const components = useMemo(
    () => ({
      a: ({
        href,
        children: linkChildren,
      }: {
        href?: string;
        children?: ReactNode;
      }) =>
        href ? (
          <button
            type="button"
            className="text-link"
            title={href}
            onClick={() => run(() => request("openLink", { url: href }))}
          >
            {linkChildren}
            <ExternalLink size={11} />
          </button>
        ) : (
          <span>{linkChildren}</span>
        ),
      img: ({ alt }: { alt?: string }) => (
        <span className="muted">[图片：{alt || "未加载"}]</span>
      ),
    }),
    [run],
  );
  return (
    <div className="markdown">
      <ReactMarkdown remarkPlugins={REMARK_PLUGINS} components={components}>
        {children}
      </ReactMarkdown>
    </div>
  );
});
