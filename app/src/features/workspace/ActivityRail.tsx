import { BookMarked, FolderTree, GitBranch, ListTree } from "lucide-react";
import { useT } from "@/shared/i18n/i18n";
import { IconButton } from "@/shared/ui/icon-button";
import { type Activity, useWorkspaceUi } from "./workspaceStore";

export function ActivityRail() {
  const t = useT();
  const { activity, sidebarVisible, setActivity } = useWorkspaceUi();
  const item = (id: Activity, label: string, icon: React.ReactNode) => (
    <IconButton
      label={label}
      aria-pressed={sidebarVisible && activity === id}
      onClick={() => setActivity(id)}
      className={sidebarVisible && activity === id ? "size-8 bg-muted" : "size-8"}
    >
      {icon}
    </IconButton>
  );
  return (
    <nav
      aria-label={t("activity.label")}
      className="flex w-11 shrink-0 flex-col items-center gap-1 border-r bg-surface py-2"
    >
      {item("explorer", t("activity.explorer"), <FolderTree className="size-[18px]" aria-hidden />)}
      {item("outline", t("activity.outline"), <ListTree className="size-[18px]" aria-hidden />)}
      <IconButton label={t("activity.bibliography")} disabled>
        <BookMarked className="size-[18px]" aria-hidden />
      </IconButton>
      <IconButton label={t("activity.sourceControl")} disabled>
        <GitBranch className="size-[18px]" aria-hidden />
      </IconButton>
    </nav>
  );
}
