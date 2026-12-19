import { memo, useMemo, type ReactNode } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { Copy, ExternalLink } from "lucide-react";
import { notify, request } from "@/lib/api";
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
      }) => {
        if (!href || !/^https?:\/\//i.test(href) || !URL.canParse(href))
          return <span>{linkChildren}</span>;
        const github =
          /^https:\/\/github\.com(?::443)?(?:[/?#]|$)/i.test(href) &&
          !/(?:\\|%5c|[\s\x00-\x1f\x7f])/i.test(href);
        return (
          <button
            type="button"
            className="text-link"
            title={github ? href : `复制外部链接：${href}`}
            aria-label={github ? undefined : `复制外部链接：${href}`}
            onClick={() => run(async () => {
              if (github) await request("openLink", { url: href });
              else {
                await request("copy", { text: href });
                notify("已复制外部链接（仅直接打开 GitHub 链接）", "success");
              }
            })}
          >
            {linkChildren}
            {github ? <ExternalLink size={11} /> : <Copy size={11} />}
          </button>
        );
      },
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
