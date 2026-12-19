import { bytes } from "@/lib/model";
import {
  useEffect,
  useId,
  useMemo,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";

/** 页面内容宽度达到这个值时，右侧显示常驻侧栏；更窄时保持原来的单栏布局。 */
export const RAIL_MIN_WIDTH = 1320;

/** 观察页面宽度，宽屏时返回 true。 */
export function useWideLayout(ref: RefObject<HTMLElement>) {
  const [wide, setWide] = useState(false);
  useLayoutEffect(() => {
    const element = ref.current;
    if (!element) return;
    let lastWide: boolean | undefined;
    const measure = () => {
      // 页面被隐藏时宽度为 0，保留上一次的结果，切回来时不闪动。
      const width = element.clientWidth;
      if (!width) return;
      const next = width >= RAIL_MIN_WIDTH;
      if (next === lastWide) return;
      lastWide = next;
      setWide(next);
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, [ref]);
  return wide;
}

/** 侧栏里的一张小卡片。 */
export function RailCard({
  title,
  extra,
  children,
  className = "",
}: {
  title: ReactNode;
  extra?: ReactNode;
  children: ReactNode;
  className?: string;
}) {
  return (
    <section className={`rail-card ${className}`}>
      <header className="rail-card-head">
        <h2>{title}</h2>
        {extra}
      </header>
      {children}
    </section>
  );
}

function speedCurve(values: number[]) {
  const max = Math.max(...values, 1);
  const step = 300 / Math.max(values.length - 1, 1);
  const ys = values.map(value => 47 - 42 * Math.max(0, value) / max);
  // 极值处切线水平，其余斜率取两侧较小值，确保贝塞尔控制点都在相邻样本之间。
  const slopes = ys.map((y, i) => {
    const left = y - ys[i - 1];
    const right = ys[i + 1] - y;
    return left * right > 0 ? Math.sign(left) * Math.min(Math.abs(left), Math.abs(right)) : 0;
  });
  let path = ys.length ? `M0 ${ys[0]}` : "";
  for (let i = 1; i < ys.length; i++) {
    path += ` C${(i - 2 / 3) * step} ${ys[i - 1] + slopes[i - 1] / 3} ${(i - 1 / 3) * step} ${ys[i] - slopes[i] / 3} ${i * step} ${ys[i]}`;
  }
  return { path, ys };
}

export function Sparkline({ values, speed }: { values: number[]; speed: number }) {
  const gradient = useId();
  const [cursor, setCursor] = useState<number | null>(null);
  const { path, ys } = useMemo(() => speedCurve(values), [values]);
  const last = values.length - 1;
  const index = cursor === null ? last : Math.min(last, cursor);
  const reading = `${last - index} 秒前 · ${bytes(values[index] ?? 0)}/s`;
  return (
    <div className="rail-speed">
      <div className="rail-speed-head">
        <small>最近 60 秒速度</small>
        <span key={cursor === null ? "live" : "sample"} className={speed > 0 || cursor !== null ? "is-live" : ""}>
          {cursor === null ? `${bytes(speed)}/s` : reading}
        </span>
      </div>
      {last >= 0 && (
        <div
          className="sparkline"
          role="slider"
          tabIndex={0}
          aria-label="查看最近下载速度"
          aria-valuemin={0}
          aria-valuemax={last}
          aria-valuenow={index}
          aria-valuetext={reading}
          onKeyDown={event => {
            if (event.key === "ArrowLeft" || event.key === "ArrowDown") setCursor(Math.max(0, index - 1));
            else if (event.key === "ArrowRight" || event.key === "ArrowUp") setCursor(Math.min(last, index + 1));
            else if (event.key === "Home") setCursor(0);
            else if (event.key === "End") setCursor(last);
            else if (event.key === "Escape") setCursor(null);
            else return;
            event.preventDefault();
          }}
          onBlur={() => setCursor(null)}
          onMouseMove={event => {
            // clientX 和 rect 已含相同的 zoom，按占比换算到采样序号。
            const { left, width } = event.currentTarget.getBoundingClientRect();
            if (width) setCursor(Math.max(0, Math.min(last, Math.round((event.clientX - left) / width * last))));
          }}
          onMouseLeave={() => setCursor(null)}
        >
          <svg viewBox="0 0 300 52" preserveAspectRatio="none" aria-hidden="true">
            <defs>
              <linearGradient id={gradient} x1="0" y1="0" x2="0" y2="1">
                <stop stopColor="var(--progress)" stopOpacity=".23" />
                <stop offset="1" stopColor="var(--progress)" stopOpacity="0" />
              </linearGradient>
            </defs>
            <path className="sparkline-grid" d="M0 19H300 M0 33H300" />
            {last > 0 && <path fill={`url(#${gradient})`} d={`${path} L300 47 H0 Z`} />}
            <path className="sparkline-line" d={path} />
          </svg>
          {values[last] > 0 && <i className="live-dot" data-active style={{ top: `${ys[last] / 52 * 100}%` }} />}
          {cursor !== null && (
            <span className="sparkline-guide" style={{ left: `${last ? index / last * 100 : 100}%` }}>
              <i style={{ top: `${ys[index] / 52 * 100}%` }} />
            </span>
          )}
        </div>
      )}
    </div>
  );
}

const SAMPLE_COUNT = 60;
// 放在模块里，切换页面或侧栏重新出现时折线不会从头开始。
const samples: number[] = Array(SAMPLE_COUNT).fill(0);

/** 每秒记录一次总速度，返回最近 60 秒的数值。页面不可见时只记录、不刷新界面。 */
export function useSpeedSamples(speed: number, visible: boolean) {
  const latest = useRef(speed);
  latest.current = speed;
  const [values, setValues] = useState(() => [...samples]);
  const shown = useRef(visible);
  shown.current = visible;
  useEffect(() => {
    const timer = setInterval(() => {
      samples.push(latest.current);
      samples.splice(0, samples.length - SAMPLE_COUNT);
      if (shown.current) setValues([...samples]);
    }, 1000);
    return () => clearInterval(timer);
  }, []);
  useEffect(() => {
    if (visible) setValues([...samples]);
  }, [visible]);
  return values;
}
