import type { ActivityRow } from "./activityTransfers";

export function activeDownload({ kind, state, id, downloading }: Pick<ActivityRow, "kind" | "state" | "id" | "downloading">) {
  if (state !== "running" && state !== "processing") return false;
  switch (kind) {
    case "install":
    case "stremio":
    case "theme":
    case "soundbite":
      return true;
    case "batch":
      // RS also lists local moves, library rescans and links to streamed themes.
      if (id === "batch:refreshMusic" || id === "batch:artistSearch") return downloading === true;
      return !id.startsWith("move:") && id !== "batch:gameThemesStream";
    default:
      return false;
  }
}

// Order releases and renewals even if the user toggles the setting during a transfer.
export function downloadLease(report: (active: boolean) => Promise<void>) {
  let pending = Promise.resolve();
  const send = (active: boolean) => {
    pending = pending.then(() => report(active)).catch(error => console.warn("Download activity", error));
  };
  return (confirmed = () => true) => {
    const renew = () => send(confirmed());
    renew();
    const timer = setInterval(renew, 10_000);
    return () => {
      clearInterval(timer);
      send(false);
    };
  };
}
