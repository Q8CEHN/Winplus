import { Button } from "antd";
import type { FC } from "react";
import { useState } from "react";
import { winplusCheckUpdate, winplusInstallUpdate } from "@/commands";
import { useTauriListen } from "@/hooks/useTauriListen";
import { getMessageApi, getModalApi } from "@/utils/feedback";

interface Progress {
  downloaded: number;
  total: number;
}

type Phase = "idle" | "checking" | "downloading" | "restarting";

const errorText = (error: unknown) => {
  if (typeof error === "object" && error !== null && "message" in error) {
    return String((error as { message: unknown }).message);
  }

  return String(error);
};

/**
 * 设置页标题栏的「检查更新」按钮：
 * 检查 → 有新版本时弹窗显示更新说明 → 下载（显示进度）→ 校验后自动替换并重启。
 */
const UpdateButton: FC = () => {
  const [phase, setPhase] = useState<Phase>("idle");
  const [percent, setPercent] = useState(0);

  useTauriListen<Progress>("update://progress", ({ payload }) => {
    if (payload.total > 0) {
      setPercent(
        Math.min(100, Math.floor((payload.downloaded / payload.total) * 100)),
      );
    }
  });

  const install = async () => {
    setPercent(0);
    setPhase("downloading");
    try {
      await winplusInstallUpdate();
      setPhase("restarting");
    } catch (error) {
      setPhase("idle");
      getMessageApi().error(`更新失败：${errorText(error)}`);
    }
  };

  const check = async () => {
    setPhase("checking");
    try {
      const info = await winplusCheckUpdate();
      setPhase("idle");
      if (!info.available) {
        getMessageApi().success(`已是最新版本（${info.currentVersion}）`);
        return;
      }

      getModalApi().confirm({
        cancelText: "以后再说",
        content: (
          <div className="max-h-60 overflow-auto whitespace-pre-wrap text-sm">
            {`当前版本 ${info.currentVersion} → 新版本 ${info.latestVersion}\n\n${
              info.notes?.trim() || "（没有更新说明）"
            }`}
          </div>
        ),
        okText: "立即更新",
        onOk: () => {
          void install();
        },
        title: `发现新版本 ${info.latestVersion}`,
      });
    } catch (error) {
      setPhase("idle");
      getMessageApi().error(`检查更新失败：${errorText(error)}`);
    }
  };

  const label =
    phase === "checking"
      ? "检查中…"
      : phase === "downloading"
        ? `下载中 ${percent}%`
        : phase === "restarting"
          ? "正在重启…"
          : "检查更新";

  return (
    <Button
      disabled={phase !== "idle"}
      loading={phase === "checking"}
      onClick={check}
      size="small"
    >
      {label}
    </Button>
  );
};

export default UpdateButton;
