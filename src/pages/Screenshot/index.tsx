import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import "./index.scss";

/** 截图坐标统一用截图的物理像素。 */
interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

interface CaptureInfo {
  width: number;
  height: number;
  windows: Rect[];
}

type Tool = "rect" | "ellipse" | "arrow" | "pen" | "mosaic" | "text";

interface LineShape {
  kind: "rect" | "ellipse" | "arrow";
  color: string;
  width: number;
  x1: number;
  y1: number;
  x2: number;
  y2: number;
}

interface PathShape {
  kind: "pen" | "mosaic";
  color: string;
  width: number;
  points: [number, number][];
}

interface TextShape {
  kind: "text";
  color: string;
  fontSize: number;
  x: number;
  y: number;
  text: string;
}

type Shape = LineShape | PathShape | TextShape;

type Drag =
  | { mode: "new"; sx: number; sy: number; moved: boolean }
  | { mode: "move"; sx: number; sy: number; orig: Rect }
  | { mode: "resize"; handle: string; sx: number; sy: number; orig: Rect }
  | { mode: "draw"; shape: Shape };

interface TextEdit {
  x: number;
  y: number;
  value: string;
}

const ACCENT = "#07c160";
const COLORS = [
  "#f5222d",
  "#faad14",
  "#52c41a",
  "#1677ff",
  "#ffffff",
  "#222222",
];
/** 三档粗细（CSS 像素，按缩放换算成物理像素）。 */
const LINE_WIDTHS = [2, 4, 7];
const MOSAIC_WIDTHS = [16, 28, 44];
const FONT_SIZES = [16, 22, 30];
const FONT_FAMILY = '"Microsoft YaHei", "PingFang SC", sans-serif';

const TOOLS: { id: Tool; icon: string; title: string }[] = [
  { icon: "i-lucide:square", id: "rect", title: "矩形" },
  { icon: "i-lucide:circle", id: "ellipse", title: "椭圆" },
  { icon: "i-lucide:move-up-right", id: "arrow", title: "箭头" },
  { icon: "i-lucide:pencil", id: "pen", title: "画笔" },
  { icon: "i-lucide:grid-3x3", id: "mosaic", title: "马赛克" },
  { icon: "i-lucide:type", id: "text", title: "文字" },
];

const HANDLE_CURSORS: Record<string, string> = {
  e: "ew-resize",
  n: "ns-resize",
  ne: "nesw-resize",
  nw: "nwse-resize",
  s: "ns-resize",
  se: "nwse-resize",
  sw: "nesw-resize",
  w: "ew-resize",
};

function normRect(x1: number, y1: number, x2: number, y2: number): Rect {
  return {
    h: Math.round(Math.abs(y2 - y1)),
    w: Math.round(Math.abs(x2 - x1)),
    x: Math.round(Math.min(x1, x2)),
    y: Math.round(Math.min(y1, y2)),
  };
}

function inside(r: Rect, x: number, y: number) {
  return x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h;
}

function handlePoints(r: Rect): Record<string, [number, number]> {
  const cx = r.x + r.w / 2;
  const cy = r.y + r.h / 2;
  return {
    e: [r.x + r.w, cy],
    n: [cx, r.y],
    ne: [r.x + r.w, r.y],
    nw: [r.x, r.y],
    s: [cx, r.y + r.h],
    se: [r.x + r.w, r.y + r.h],
    sw: [r.x, r.y + r.h],
    w: [r.x, cy],
  };
}

function drawArrow(
  ctx: CanvasRenderingContext2D,
  shape: LineShape,
) {
  const { x1, y1, x2, y2, width, color } = shape;
  const len = Math.hypot(x2 - x1, y2 - y1);
  if (len < 1) return;
  const angle = Math.atan2(y2 - y1, x2 - x1);
  const head = Math.min(Math.max(width * 4.5, 12), len * 0.6);
  const spread = 0.42;
  // 箭身做成由细到粗的实心楔形，箭头为三角形。
  const baseX = x2 - head * 0.8 * Math.cos(angle);
  const baseY = y2 - head * 0.8 * Math.sin(angle);
  const nx = -Math.sin(angle);
  const ny = Math.cos(angle);
  const tail = width * 0.25;
  const neck = width * 0.75;
  ctx.fillStyle = color;
  ctx.beginPath();
  ctx.moveTo(x1 + nx * tail, y1 + ny * tail);
  ctx.lineTo(baseX + nx * neck, baseY + ny * neck);
  ctx.lineTo(
    x2 - head * Math.cos(angle - spread),
    y2 - head * Math.sin(angle - spread),
  );
  ctx.lineTo(x2, y2);
  ctx.lineTo(
    x2 - head * Math.cos(angle + spread),
    y2 - head * Math.sin(angle + spread),
  );
  ctx.lineTo(baseX - nx * neck, baseY - ny * neck);
  ctx.lineTo(x1 - nx * tail, y1 - ny * tail);
  ctx.closePath();
  ctx.fill();
}

function drawShape(
  ctx: CanvasRenderingContext2D,
  shape: Shape,
  mosaic: HTMLCanvasElement | null,
) {
  ctx.save();
  ctx.lineCap = "round";
  ctx.lineJoin = "round";
  switch (shape.kind) {
    case "rect": {
      const r = normRect(shape.x1, shape.y1, shape.x2, shape.y2);
      ctx.strokeStyle = shape.color;
      ctx.lineWidth = shape.width;
      ctx.strokeRect(r.x, r.y, r.w, r.h);
      break;
    }
    case "ellipse": {
      const r = normRect(shape.x1, shape.y1, shape.x2, shape.y2);
      ctx.strokeStyle = shape.color;
      ctx.lineWidth = shape.width;
      ctx.beginPath();
      ctx.ellipse(
        r.x + r.w / 2,
        r.y + r.h / 2,
        Math.max(r.w / 2, 0.5),
        Math.max(r.h / 2, 0.5),
        0,
        0,
        Math.PI * 2,
      );
      ctx.stroke();
      break;
    }
    case "arrow":
      drawArrow(ctx, shape as LineShape);
      break;
    case "pen":
    case "mosaic": {
      if (shape.kind === "mosaic") {
        if (!mosaic) break;
        const pattern = ctx.createPattern(mosaic, "no-repeat");
        if (!pattern) break;
        ctx.strokeStyle = pattern;
      } else {
        ctx.strokeStyle = shape.color;
      }
      ctx.lineWidth = shape.width;
      ctx.beginPath();
      const [first, ...rest] = shape.points;
      ctx.moveTo(first[0], first[1]);
      if (rest.length === 0) {
        ctx.lineTo(first[0] + 0.1, first[1] + 0.1);
      }
      for (const [x, y] of rest) ctx.lineTo(x, y);
      ctx.stroke();
      break;
    }
    case "text": {
      ctx.fillStyle = shape.color;
      ctx.font = `${shape.fontSize}px ${FONT_FAMILY}`;
      ctx.textBaseline = "top";
      const lineHeight = shape.fontSize * 1.3;
      shape.text.split("\n").forEach((line, index) => {
        ctx.fillText(line, shape.x, shape.y + index * lineHeight);
      });
      break;
    }
  }
  ctx.restore();
}

function isMeaningful(shape: Shape) {
  switch (shape.kind) {
    case "rect":
    case "ellipse":
    case "arrow":
      return Math.hypot(shape.x2 - shape.x1, shape.y2 - shape.y1) > 4;
    case "pen":
      return shape.points.length > 2;
    case "mosaic":
      return true;
    case "text":
      return shape.text.trim().length > 0;
  }
}

const Screenshot = () => {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const baseRef = useRef<HTMLCanvasElement | null>(null);
  const mosaicRef = useRef<HTMLCanvasElement | null>(null);
  const infoRef = useRef<CaptureInfo | null>(null);
  const selRef = useRef<Rect | null>(null);
  const hoverRef = useRef<Rect | null>(null);
  const shapesRef = useRef<Shape[]>([]);
  const dragRef = useRef<Drag | null>(null);
  const frameRef = useRef(0);
  const toolRef = useRef<Tool | null>(null);
  const busyRef = useRef(false);
  /** 定格画面的传输任务；导出前要等它完成。 */
  const pixelsRef = useRef<Promise<void> | null>(null);
  const toolbarRef = useRef<HTMLDivElement>(null);
  const textRef = useRef<HTMLTextAreaElement>(null);

  const [ready, setReady] = useState(false);
  const [sel, setSel] = useState<Rect | null>(null);
  const [dragging, setDragging] = useState(false);
  const [tool, setTool] = useState<Tool | null>(null);
  const [color, setColor] = useState(COLORS[0]);
  const [sizeIdx, setSizeIdx] = useState(1);
  const [shapeCount, setShapeCount] = useState(0);
  const [textEdit, setTextEdit] = useState<TextEdit | null>(null);
  const [toolbarPos, setToolbarPos] = useState({ left: 0, top: 0 });
  const [cursor, setCursor] = useState("crosshair");

  toolRef.current = tool;

  /** CSS 像素 → 截图物理像素的倍率。 */
  const scale = () => {
    const canvas = canvasRef.current;
    if (!canvas || canvas.clientWidth === 0) return 1;
    return canvas.width / canvas.clientWidth;
  };

  const toImage = (event: { clientX: number; clientY: number }) => {
    const s = scale();
    return { x: event.clientX * s, y: event.clientY * s };
  };

  const fullRect = (): Rect => {
    const info = infoRef.current;
    return { h: info?.height ?? 0, w: info?.width ?? 0, x: 0, y: 0 };
  };

  const ensureMosaic = () => {
    const base = baseRef.current;
    if (mosaicRef.current || !base) return mosaicRef.current;
    const block = Math.max(8, Math.round(10 * scale()));
    const small = document.createElement("canvas");
    small.width = Math.max(1, Math.ceil(base.width / block));
    small.height = Math.max(1, Math.ceil(base.height / block));
    small.getContext("2d")?.drawImage(base, 0, 0, small.width, small.height);
    const mosaic = document.createElement("canvas");
    mosaic.width = base.width;
    mosaic.height = base.height;
    const mctx = mosaic.getContext("2d");
    if (mctx) {
      mctx.imageSmoothingEnabled = false;
      mctx.drawImage(small, 0, 0, mosaic.width, mosaic.height);
    }
    mosaicRef.current = mosaic;
    return mosaic;
  };

  const render = useCallback(() => {
    frameRef.current = 0;
    const canvas = canvasRef.current;
    const base = baseRef.current;
    const ctx = canvas?.getContext("2d");
    if (!canvas || !ctx) return;
    const s = scale();
    // 定格画面还没传过来时窗口是透明的：遮罩直接盖在真实屏幕上，框选区域“挖空”透出屏幕。
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    if (base) ctx.drawImage(base, 0, 0);
    ctx.fillStyle = "rgba(0, 0, 0, 0.45)";
    ctx.fillRect(0, 0, canvas.width, canvas.height);

    const selection = selRef.current;
    const target = selection ?? hoverRef.current;
    if (!target) return;

    ctx.save();
    ctx.beginPath();
    ctx.rect(target.x, target.y, target.w, target.h);
    ctx.clip();
    if (base) {
      ctx.drawImage(base, 0, 0);
    } else {
      ctx.clearRect(target.x, target.y, target.w, target.h);
    }
    if (selection) {
      for (const shape of shapesRef.current) {
        drawShape(ctx, shape, mosaicRef.current);
      }
      const drag = dragRef.current;
      if (drag?.mode === "draw") drawShape(ctx, drag.shape, mosaicRef.current);
    }
    ctx.restore();

    const border = Math.max(1, Math.round((selection ? 1.5 : 3) * s));
    ctx.strokeStyle = ACCENT;
    ctx.lineWidth = border;
    ctx.strokeRect(
      target.x + border / 2,
      target.y + border / 2,
      Math.max(0, target.w - border),
      Math.max(0, target.h - border),
    );

    if (selection && !toolRef.current) {
      const size = Math.round(5 * s);
      ctx.fillStyle = ACCENT;
      for (const [hx, hy] of Object.values(handlePoints(selection))) {
        ctx.fillRect(hx - size / 2, hy - size / 2, size, size);
      }
    }

    // 尺寸标签
    const label = `${target.w} × ${target.h}`;
    const fontSize = Math.round(12 * s);
    ctx.font = `${fontSize}px ${FONT_FAMILY}`;
    const padX = 6 * s;
    const labelW = ctx.measureText(label).width + padX * 2;
    const labelH = fontSize + 8 * s;
    let ly = target.y - labelH - 4 * s;
    if (ly < 0) ly = target.y + 4 * s;
    const lx = Math.min(target.x, canvas.width - labelW);
    ctx.fillStyle = "rgba(0, 0, 0, 0.72)";
    ctx.fillRect(lx, ly, labelW, labelH);
    ctx.fillStyle = "#fff";
    ctx.textBaseline = "middle";
    ctx.fillText(label, lx + padX, ly + labelH / 2);
  }, []);

  const redraw = useCallback(() => {
    if (!frameRef.current) {
      frameRef.current = requestAnimationFrame(render);
    }
  }, [render]);

  /** 每次截图开始前清空上一次的状态。 */
  const resetAll = () => {
    selRef.current = null;
    hoverRef.current = null;
    shapesRef.current = [];
    dragRef.current = null;
    mosaicRef.current = null;
    busyRef.current = false;
    setSel(null);
    setTool(null);
    setTextEdit(null);
    setShapeCount(0);
    setDragging(false);
    setCursor("crosshair");
    setReady(false);
  };

  /** 截图结束后释放画布内存（窗口隐藏留作下次复用）。 */
  const releaseCanvas = () => {
    baseRef.current = null;
    mosaicRef.current = null;
    const canvas = canvasRef.current;
    if (canvas) {
      canvas.width = 1;
      canvas.height = 1;
    }
  };

  // 载入截图像素：页面加载时取一次（现建窗口的情况），之后每次收到 begin 事件再取。
  useEffect(() => {
    document.documentElement.classList.add("winv-shot-root");
    let cancelled = false;
    const load = async () => {
      let info: CaptureInfo;
      try {
        info = await invoke<CaptureInfo>("screenshot_info");
      } catch {
        return; // 预建窗口刚加载时还没有截图，正常。
      }
      if (cancelled) return;
      resetAll();
      baseRef.current = null;
      infoRef.current = info;
      const canvas = canvasRef.current;
      if (canvas) {
        canvas.width = info.width;
        canvas.height = info.height;
      }
      hoverRef.current = fullRect();
      render();
      setReady(true);
      // 先显示（透明窗口 + 遮罩），不等整屏像素；也不用 requestAnimationFrame（隐藏时会被暂停）。
      void invoke("screenshot_show");

      // 定格画面在后台传输，到了再无缝替换。
      const pixels = (async () => {
        const buffer = await invoke<ArrayBuffer>("screenshot_pixels");
        const base = document.createElement("canvas");
        base.width = info.width;
        base.height = info.height;
        base
          .getContext("2d")
          ?.putImageData(
            new ImageData(new Uint8ClampedArray(buffer), info.width, info.height),
            0,
            0,
          );
        if (infoRef.current !== info) return;
        baseRef.current = base;
        if (shapesRef.current.some((shape) => shape.kind === "mosaic") || toolRef.current === "mosaic") {
          ensureMosaic();
        }
        render();
      })();
      pixelsRef.current = pixels;
      // 传输失败（例如用户已按 Esc 取消）不影响当前界面。
      await pixels.catch(() => undefined);
    };
    const run = () => {
      load().catch(() => {
        void invoke("screenshot_cancel");
      });
    };
    run();
    const unlisten = listen("screenshot://begin", run);
    return () => {
      cancelled = true;
      void unlisten.then((off) => off());
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    redraw();
  }, [tool, sel, shapeCount, redraw]);

  // 工具条位置：选区下方右对齐，放不下时放上方，再不行放选区内部。
  useLayoutEffect(() => {
    if (!sel) return;
    const s = scale();
    const bar = toolbarRef.current;
    const width = bar?.offsetWidth ?? 420;
    const height = bar?.offsetHeight ?? 44;
    const left = Math.min(
      Math.max(4, (sel.x + sel.w) / s - width),
      window.innerWidth - width - 4,
    );
    let top = (sel.y + sel.h) / s + 8;
    if (top + height > window.innerHeight - 4) {
      top = sel.y / s - height - 8;
      if (top < 4) top = (sel.y + sel.h) / s - height - 8;
    }
    setToolbarPos({ left, top: Math.max(4, top) });
  }, [sel, tool, dragging]);

  const cancel = useCallback(() => {
    void invoke("screenshot_cancel").finally(() => {
      resetAll();
      releaseCanvas();
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const commitText = useCallback(() => {
    setTextEdit((current) => {
      if (current && current.value.trim()) {
        const s = scale();
        shapesRef.current.push({
          color,
          fontSize: Math.round(FONT_SIZES[sizeIdx] * s),
          kind: "text",
          text: current.value,
          x: current.x,
          y: current.y,
        });
        setShapeCount(shapesRef.current.length);
      }
      return null;
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [color, sizeIdx]);

  const finish = useCallback(
    async (action: "copy" | "save") => {
      if (!baseRef.current && pixelsRef.current) {
        await pixelsRef.current.catch(() => undefined);
      }
      const selection = selRef.current;
      const base = baseRef.current;
      if (!selection || !base || busyRef.current) return;
      if (selection.w < 1 || selection.h < 1) return;
      busyRef.current = true;
      // 正在输入的文字也要带上。
      const pending = textRef.current?.value;
      const shapes = [...shapesRef.current];
      if (textEdit && pending?.trim()) {
        shapes.push({
          color,
          fontSize: Math.round(FONT_SIZES[sizeIdx] * scale()),
          kind: "text",
          text: pending,
          x: textEdit.x,
          y: textEdit.y,
        });
      }
      const out = document.createElement("canvas");
      out.width = selection.w;
      out.height = selection.h;
      const ctx = out.getContext("2d");
      if (!ctx) return;
      ctx.translate(-selection.x, -selection.y);
      ctx.drawImage(base, 0, 0);
      for (const shape of shapes) drawShape(ctx, shape, mosaicRef.current);
      const blob = await new Promise<Blob | null>((resolve) => {
        out.toBlob(resolve, "image/png");
      });
      if (!blob) {
        busyRef.current = false;
        return;
      }
      const bytes = new Uint8Array(await blob.arrayBuffer());
      try {
        await invoke("screenshot_finish", bytes, {
          headers: { "x-action": action },
        });
        resetAll();
        releaseCanvas();
      } catch {
        cancel();
      }
    },
    [cancel, color, sizeIdx, textEdit],
  );

  const undo = useCallback(() => {
    if (shapesRef.current.length === 0) return;
    shapesRef.current.pop();
    setShapeCount(shapesRef.current.length);
  }, []);

  const resetSelection = () => {
    selRef.current = null;
    shapesRef.current = [];
    setShapeCount(0);
    setSel(null);
    setTool(null);
    setTextEdit(null);
    hoverRef.current = fullRect();
    setCursor("crosshair");
    redraw();
  };

  // 全局快捷键（窗口内）。
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const typing = event.target instanceof HTMLTextAreaElement;
      if (event.key === "Escape") {
        event.preventDefault();
        if (typing) {
          setTextEdit(null);
        } else {
          cancel();
        }
        return;
      }
      if (typing) return;
      if (event.key === "Enter" && selRef.current) {
        event.preventDefault();
        void finish("copy");
      } else if (event.ctrlKey && event.key.toLowerCase() === "z") {
        event.preventDefault();
        undo();
      } else if (event.ctrlKey && event.key.toLowerCase() === "c") {
        event.preventDefault();
        void finish("copy");
      } else if (event.ctrlKey && event.key.toLowerCase() === "s") {
        event.preventDefault();
        void finish("save");
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [cancel, finish, undo]);

  const hitHandle = (r: Rect, x: number, y: number) => {
    const radius = 8 * scale();
    for (const [name, [hx, hy]] of Object.entries(handlePoints(r))) {
      if (Math.abs(x - hx) <= radius && Math.abs(y - hy) <= radius) return name;
    }
    return null;
  };

  const lineWidth = () => Math.round(LINE_WIDTHS[sizeIdx] * scale());

  const onPointerDown = (event: ReactPointerEvent<HTMLCanvasElement>) => {
    if (event.button !== 0 || !ready) return;
    const { x, y } = toImage(event);
    const selection = selRef.current;

    if (textEdit) {
      commitText();
      return;
    }

    event.currentTarget.setPointerCapture(event.pointerId);

    if (!selection) {
      dragRef.current = { mode: "new", moved: false, sx: x, sy: y };
      return;
    }

    if (tool) {
      if (!inside(selection, x, y)) return;
      if (tool === "text") {
        setTextEdit({ value: "", x: Math.round(x), y: Math.round(y) });
        return;
      }
      if (tool === "pen" || tool === "mosaic") {
        if (tool === "mosaic") ensureMosaic();
        dragRef.current = {
          mode: "draw",
          shape: {
            color,
            kind: tool,
            points: [[x, y]],
            width:
              tool === "mosaic"
                ? Math.round(MOSAIC_WIDTHS[sizeIdx] * scale())
                : lineWidth(),
          },
        };
      } else {
        dragRef.current = {
          mode: "draw",
          shape: { color, kind: tool, width: lineWidth(), x1: x, x2: x, y1: y, y2: y },
        };
      }
      redraw();
      return;
    }

    const handle = hitHandle(selection, x, y);
    if (handle) {
      dragRef.current = { handle, mode: "resize", orig: { ...selection }, sx: x, sy: y };
      setDragging(true);
    } else if (inside(selection, x, y)) {
      dragRef.current = { mode: "move", orig: { ...selection }, sx: x, sy: y };
      setDragging(true);
    }
  };

  const onPointerMove = (event: ReactPointerEvent<HTMLCanvasElement>) => {
    if (!ready) return;
    const { x, y } = toImage(event);
    const drag = dragRef.current;
    const info = infoRef.current;
    if (!info) return;

    if (!drag) {
      const selection = selRef.current;
      if (!selection) {
        const found = info.windows.find((r) => inside(r, x, y)) ?? fullRect();
        const prev = hoverRef.current;
        if (
          !prev ||
          prev.x !== found.x ||
          prev.y !== found.y ||
          prev.w !== found.w ||
          prev.h !== found.h
        ) {
          hoverRef.current = found;
          redraw();
        }
        setCursor("crosshair");
      } else if (tool) {
        setCursor(
          inside(selection, x, y) ? (tool === "text" ? "text" : "crosshair") : "default",
        );
      } else {
        const handle = hitHandle(selection, x, y);
        setCursor(
          handle ? HANDLE_CURSORS[handle] : inside(selection, x, y) ? "move" : "default",
        );
      }
      return;
    }

    switch (drag.mode) {
      case "new": {
        if (!drag.moved && Math.hypot(x - drag.sx, y - drag.sy) > 4 * scale()) {
          drag.moved = true;
          setDragging(true);
        }
        if (drag.moved) {
          const cx = Math.min(Math.max(x, 0), info.width);
          const cy = Math.min(Math.max(y, 0), info.height);
          selRef.current = normRect(drag.sx, drag.sy, cx, cy);
          hoverRef.current = null;
        }
        break;
      }
      case "move": {
        const { orig } = drag;
        const nx = Math.min(Math.max(orig.x + x - drag.sx, 0), info.width - orig.w);
        const ny = Math.min(Math.max(orig.y + y - drag.sy, 0), info.height - orig.h);
        selRef.current = { ...orig, x: Math.round(nx), y: Math.round(ny) };
        break;
      }
      case "resize": {
        const { orig, handle } = drag;
        let x1 = orig.x;
        let y1 = orig.y;
        let x2 = orig.x + orig.w;
        let y2 = orig.y + orig.h;
        const dx = x - drag.sx;
        const dy = y - drag.sy;
        if (handle.includes("w")) x1 += dx;
        if (handle.includes("e")) x2 += dx;
        if (handle.includes("n")) y1 += dy;
        if (handle.includes("s")) y2 += dy;
        const clampX = (v: number) => Math.min(Math.max(v, 0), info.width);
        const clampY = (v: number) => Math.min(Math.max(v, 0), info.height);
        selRef.current = normRect(clampX(x1), clampY(y1), clampX(x2), clampY(y2));
        break;
      }
      case "draw": {
        const shape = drag.shape;
        if ("points" in shape) {
          shape.points.push([x, y]);
        } else if ("x2" in shape) {
          shape.x2 = x;
          shape.y2 = y;
          if (event.shiftKey && shape.kind !== "arrow") {
            // Shift：正方形 / 正圆
            const side = Math.max(Math.abs(x - shape.x1), Math.abs(y - shape.y1));
            shape.x2 = shape.x1 + Math.sign(x - shape.x1 || 1) * side;
            shape.y2 = shape.y1 + Math.sign(y - shape.y1 || 1) * side;
          }
        }
        break;
      }
    }
    redraw();
  };

  const onPointerUp = (event: ReactPointerEvent<HTMLCanvasElement>) => {
    const drag = dragRef.current;
    dragRef.current = null;
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
    if (!drag) return;

    if (drag.mode === "new") {
      const chosen = drag.moved ? selRef.current : hoverRef.current ?? fullRect();
      if (chosen && chosen.w >= 2 && chosen.h >= 2) {
        selRef.current = { ...chosen };
        hoverRef.current = null;
        setSel({ ...chosen });
        setCursor("move");
      } else {
        selRef.current = null;
        hoverRef.current = fullRect();
      }
    } else if (drag.mode === "move" || drag.mode === "resize") {
      if (selRef.current) setSel({ ...selRef.current });
    } else if (drag.mode === "draw") {
      if (isMeaningful(drag.shape)) {
        shapesRef.current.push(drag.shape);
        setShapeCount(shapesRef.current.length);
      }
    }
    setDragging(false);
    redraw();
  };

  const onDoubleClick = (event: React.MouseEvent<HTMLCanvasElement>) => {
    const selection = selRef.current;
    if (!selection || tool === "text") return;
    const { x, y } = toImage(event);
    if (inside(selection, x, y)) void finish("copy");
  };

  const onContextMenu = (event: React.MouseEvent) => {
    event.preventDefault();
    if (textEdit) {
      setTextEdit(null);
    } else if (selRef.current) {
      resetSelection();
    } else {
      cancel();
    }
  };

  const pickTool = (next: Tool) => {
    if (textEdit) commitText();
    setTool((current) => (current === next ? null : next));
  };

  const onTextKey = (event: ReactKeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      commitText();
    }
  };

  const s = ready ? scale() : 1;
  const showToolbar = sel && !dragging;
  const sizeValues = tool === "mosaic" ? [8, 12, 16] : tool === "text" ? [10, 13, 16] : [6, 9, 12];

  return (
    <div className="winv-shot" onContextMenu={onContextMenu}>
      <canvas
        onDoubleClick={onDoubleClick}
        onMouseDown={(event) => event.preventDefault()}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={onPointerUp}
        ref={canvasRef}
        style={{ cursor }}
      />

      {textEdit && (
        <textarea
          autoFocus
          className="winv-shot-text"
          onBlur={commitText}
          onChange={(event) => {
            const value = event.target.value;
            setTextEdit((current) => (current ? { ...current, value } : current));
          }}
          onKeyDown={onTextKey}
          ref={textRef}
          rows={Math.max(1, textEdit.value.split("\n").length)}
          spellCheck={false}
          style={{
            color,
            fontSize: FONT_SIZES[sizeIdx],
            left: textEdit.x / s,
            top: textEdit.y / s,
          }}
          value={textEdit.value}
        />
      )}

      {showToolbar && (
        <div
          className="winv-shot-bar"
          onPointerDown={(event) => event.stopPropagation()}
          ref={toolbarRef}
          style={{ left: toolbarPos.left, top: toolbarPos.top }}
        >
          <div className="winv-shot-tools">
            {TOOLS.map((item) => (
              <button
                className={tool === item.id ? "active" : ""}
                key={item.id}
                onClick={() => pickTool(item.id)}
                title={item.title}
                type="button"
              >
                <i className={item.icon} />
              </button>
            ))}
            <span className="sep" />
            <button
              disabled={shapeCount === 0}
              onClick={undo}
              title="撤销 (Ctrl+Z)"
              type="button"
            >
              <i className="i-lucide:undo-2" />
            </button>
            <button
              onClick={() => void finish("save")}
              title="保存到截图文件夹并复制 (Ctrl+S)"
              type="button"
            >
              <i className="i-lucide:download" />
            </button>
            <span className="sep" />
            <button className="cancel" onClick={cancel} title="退出截图 (Esc)" type="button">
              <i className="i-lucide:x" />
            </button>
            <button
              className="done"
              onClick={() => void finish("copy")}
              title="完成，复制到剪贴板 (Enter / 双击)"
              type="button"
            >
              <i className="i-lucide:check" />
              <span>完成</span>
            </button>
          </div>

          {tool && (
            <div className="winv-shot-options">
              {sizeValues.map((dot, index) => (
                <button
                  className={`size ${sizeIdx === index ? "active" : ""}`}
                  key={dot}
                  onClick={() => setSizeIdx(index)}
                  title={["小", "中", "大"][index]}
                  type="button"
                >
                  <span style={{ height: dot, width: dot }} />
                </button>
              ))}
              {tool !== "mosaic" && (
                <>
                  <span className="sep" />
                  {COLORS.map((value) => (
                    <button
                      className={`color ${color === value ? "active" : ""}`}
                      key={value}
                      onClick={() => setColor(value)}
                      type="button"
                    >
                      <span style={{ background: value }} />
                    </button>
                  ))}
                </>
              )}
            </div>
          )}
        </div>
      )}

      {ready && !sel && (
        <div className="winv-shot-tip">
          拖动框选区域，单击选中窗口 · 右键 / Esc 退出
        </div>
      )}
    </div>
  );
};

export default Screenshot;
