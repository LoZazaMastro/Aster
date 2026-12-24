import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { carriesFailure } from "./failureCodes";
import { t } from "./i18n";
import { toast } from "./store";

type ToolStatus = { phase: string; percent: number; version: string };
let warned = false;
export function reportExtractorFailure(error: unknown): never {
  if (!warned && (carriesFailure(error, "youtube.unavailable") || carriesFailure(error, "theme.download_failed"))) {
    warned = true;
    toast(t("If streaming or downloading keeps failing, update yt-dlp in Settings → Game themes."), "warn");
  }
  throw error;
}

export function useYouTubeTool(active: boolean) {
  const [status, setStatus] = useState<ToolStatus>();
  useEffect(() => {
    if (!active) return;
    let live = true;
    let timer: number | undefined;
    const read = async () => {
      try {
        const value = await invoke<ToolStatus>("youtube_tool_status");
        if (!live) return;
        setStatus(value);
        if (["checking", "downloading", "verifying"].includes(value.phase)) timer = window.setTimeout(read, 450);
      } catch { /* The manual update remains available when the bundled tool is missing. */ }
    };
    void read();
    window.addEventListener("aster-youtube-tool", read);
    return () => { live = false; window.clearTimeout(timer); window.removeEventListener("aster-youtube-tool", read); };
  }, [active]);
  async function update() {
    if (status && ["checking", "downloading", "verifying"].includes(status.phase)) return;
    setStatus({phase:"checking",percent:0,version:""});
    const job = invoke<ToolStatus>("update_youtube_tool");
    window.setTimeout(() => window.dispatchEvent(new Event("aster-youtube-tool")), 150);
    try {
      const value = await job;
      setStatus(value);
      if (value.phase === "complete") {
        warned = false;
        toast(t("yt-dlp is up to date"), "good");
      }
    } catch {
      setStatus({phase:"failed",percent:0,version:""});
      toast(t("Could not update yt-dlp"), "warn");
    }
  }
  const detail = status?.phase === "checking" ? t("Checking for updates…") :
    status?.phase === "downloading" ? t("Downloading") + " " + status.percent + "%" :
    status?.phase === "verifying" ? t("Verifying download") : status?.version || undefined;
  return { detail, update };
}
