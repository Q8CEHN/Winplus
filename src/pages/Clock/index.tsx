import "@fontsource-variable/inter/wght.css";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type { CSSProperties, FC } from "react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useSearchParams } from "react-router";
import "./index.scss";

type Theme = "dark" | "light" | "minimal";

interface ClockParts {
  date: string;
  hm: string;
  /** 与本机相差多少，如 "+1h"、"−16h"、"+5:30"；同时区为 "Local"。 */
  offset: string;
  /** 相对本机日期："Tomorrow" / "Yesterday"，同一天为空。 */
  relDay: string;
  valid: boolean;
}

function zoneParts(now: Date, timeZone: string) {
  const parts = new Intl.DateTimeFormat("en-US", {
    day: "numeric",
    hour: "2-digit",
    hourCycle: "h23",
    minute: "2-digit",
    month: "numeric",
    timeZone,
    year: "numeric",
  }).formatToParts(now);
  const get = (type: Intl.DateTimeFormatPartTypes) =>
    Number(parts.find((part) => part.type === type)?.value ?? 0);
  return {
    day: get("day"),
    hour: get("hour"),
    minute: get("minute"),
    month: get("month"),
    year: get("year"),
  };
}

function formatOffset(minutes: number) {
  if (minutes === 0) return "Local";
  const sign = minutes > 0 ? "+" : "−";
  const abs = Math.abs(minutes);
  const h = Math.floor(abs / 60);
  const m = abs % 60;
  return m === 0 ? `${sign}${h}h` : `${sign}${h}:${String(m).padStart(2, "0")}`;
}

/**
 * 按 IANA 时区格式化，夏令时由浏览器内置时区库自动处理。
 */
function formatInZone(now: Date, timeZone: string): ClockParts {
  try {
    const date = new Intl.DateTimeFormat("en-US", {
      day: "numeric",
      month: "short",
      timeZone,
      weekday: "short",
    }).format(now);
    const z = zoneParts(now, timeZone);
    const zoneAsUtc = Date.UTC(z.year, z.month - 1, z.day, z.hour, z.minute);
    const nowMinute = Math.floor(now.getTime() / 60000) * 60000;
    const zoneOffset = Math.round((zoneAsUtc - nowMinute) / 60000);
    const localOffset = -now.getTimezoneOffset();

    const zoneDay = Date.UTC(z.year, z.month - 1, z.day);
    const localDay = Date.UTC(now.getFullYear(), now.getMonth(), now.getDate());
    const dayDiff = Math.round((zoneDay - localDay) / 86400000);

    return {
      date,
      hm: `${String(z.hour).padStart(2, "0")}:${String(z.minute).padStart(2, "0")}`,
      offset: formatOffset(zoneOffset - localOffset),
      relDay: dayDiff > 0 ? "Tomorrow" : dayDiff < 0 ? "Yesterday" : "",
      valid: true,
    };
  } catch {
    return { date: "Invalid time zone", hm: "--:--", offset: "", relDay: "", valid: false };
  }
}

/** 各风格的底色（磨砂 / 透明模式下叠在背景上）。 */
function tintColor(theme: Theme, tint: number) {
  switch (theme) {
    case "light":
      return `rgba(255, 255, 255, ${Math.min(0.38 + tint, 0.95)})`;
    case "minimal":
      return `rgba(255, 255, 255, ${tint * 0.4})`;
    default:
      return `rgba(14, 18, 26, ${Math.min(0.22 + tint * 0.9, 0.92)})`;
  }
}

/**
 * 桌面城市时钟卡片：城市名、时间、日期。
 */
const Clock: FC = () => {
  const [params] = useSearchParams();
  const name = params.get("name") ?? "";
  const timeZone = params.get("tz") ?? "UTC";
  const bg = params.get("bg");
  const frost = params.get("fx") === "frost";
  const themeParam = params.get("t");
  const theme: Theme =
    themeParam === "light" || themeParam === "minimal" ? themeParam : "dark";
  const tint = Math.min(Math.max(Number(bg) || 0, 0), 100) / 100;
  const [backdrop, setBackdrop] = useState<string | null>(null);
  const [now, setNow] = useState(() => new Date());
  const [editing, setEditing] = useState(false);

  // “调整时钟位置”模式：可拖动，显示虚线框和「完成」。
  useEffect(() => {
    const off = listen<boolean>("clock://edit", (event) => setEditing(Boolean(event.payload)));
    return () => {
      void off.then((fn) => fn());
    };
  }, []);

  // 磨砂：取后端按壁纸生成的模糊底图。
  useEffect(() => {
    if (!frost) return;
    invoke<string | null>("desktop_clock_backdrop")
      .then((data) => setBackdrop(data ?? null))
      .catch(() => setBackdrop(null));
  }, [frost]);

  let cardStyle: CSSProperties | undefined;
  if (bg !== null) {
    const color = tintColor(theme, tint);
    cardStyle =
      frost && backdrop
        ? {
            background: `linear-gradient(${color}, ${color}), url("${backdrop}") center / 100% 100% no-repeat`,
          }
        : { background: color };
  }

  useEffect(() => {
    document.documentElement.classList.add("winv-clock-root");

    let timer = 0;
    const tick = () => {
      setNow(new Date());
      // 不显示秒：对齐到下一个整分钟再刷新。
      timer = window.setTimeout(tick, 60000 - (Date.now() % 60000) + 50);
    };
    tick();

    return () => {
      window.clearTimeout(timer);
    };
  }, []);

  const parts = useMemo(() => formatInZone(now, timeZone), [now, timeZone]);

  // 量出内容实际宽度，让程序把卡片收紧到刚好包住内容（几张卡片统一用最宽的）。
  const topRef = useRef<HTMLDivElement>(null);
  const timeRef = useRef<HTMLDivElement>(null);
  const reportedRef = useRef(0);
  useLayoutEffect(() => {
    const report = () => {
      const top = topRef.current?.getBoundingClientRect().width ?? 0;
      const time = timeRef.current?.getBoundingClientRect().width ?? 0;
      const width = Math.ceil(Math.max(top, time) + 2 * 18);
      if (width > 0 && Math.abs(width - reportedRef.current) > 1) {
        reportedRef.current = width;
        invoke("desktop_clock_fit", { width }).catch(() => undefined);
      }
    };
    report();
    void document.fonts?.ready.then(report);
  }, [parts.hm, parts.date, name]);

  return (
    <div
      className={`winv-clock-card theme-${theme}${editing ? " is-editing" : ""}`}
      onMouseDown={(event) => {
        if (!editing || event.button !== 0) return;
        if ((event.target as HTMLElement).closest(".winv-clock-done")) return;
        void getCurrentWindow().startDragging();
      }}
      style={cardStyle}
    >
      {editing && (
        <button
          className="winv-clock-done"
          onClick={() => {
            invoke("desktop_clock_edit", { on: false }).catch(() => undefined);
          }}
          type="button"
        >
          完成
        </button>
      )}
      <div className="winv-clock-top" ref={topRef}>
        <span className="winv-clock-city">{name || timeZone}</span>
        <span className="winv-clock-date">{parts.date}</span>
      </div>
      <div className="winv-clock-time" ref={timeRef}>
        {parts.hm}
      </div>
    </div>
  );
};

export default Clock;
