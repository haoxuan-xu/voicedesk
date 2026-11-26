import type { ReactNode } from "react";
import { RowList } from "@/components/shared/RowList";

export function Group({
  title,
  titleHint,
  description,
  action,
  children,
}: {
  title: string;
  titleHint?: string;
  description?: string;
  action?: ReactNode;
  children: ReactNode;
}) {
  return (
    <RowList
      title={title}
      titleHint={titleHint}
      description={description}
      action={action}
      className="settings-group"
    >
      {children}
    </RowList>
  );
}
