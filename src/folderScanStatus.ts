import type { FolderScanIssue } from "./asterApi";
import { t } from "./i18n";

const reasons: Record<FolderScanIssue, string> = {
  entryLimit: "The folder contains too many entries to scan. Choose a smaller folder.",
  candidateLimit: "The folder contains too many game executables. Choose a smaller folder.",
  unreadableEntries: "Aster could not read some files or folders.",
};

export function folderScanWarning(issue?: FolderScanIssue) {
  return t(issue ? reasons[issue] : "Folder scan incomplete");
}
