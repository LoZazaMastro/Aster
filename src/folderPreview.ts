export const folderPreview = import.meta.env.DEV
  && typeof window !== "undefined"
  && ["127.0.0.1", "localhost"].includes(window.location.hostname)
  && window.location.port === "5178";

export async function previewFolderRequest<T>(scope: "folders" | "games" | "music", folder: string | null, images = false): Promise<T> {
  const response = await fetch("/__aster_preview/" + scope, {
    method: "POST",
    headers: { "Content-Type": "application/json", "X-Aster-Preview": "folders-v1" },
    body: JSON.stringify({ folder, images }),
    credentials: "same-origin",
  });
  if (!response.ok) throw new Error("Could not open the selected folder");
  return response.json() as Promise<T>;
}
