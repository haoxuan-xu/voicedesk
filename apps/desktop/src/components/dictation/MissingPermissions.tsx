import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { MessageDialog } from "@/components/shared/MessageDialog";
import { Button } from "@/components/ui/button";
import { useDictation } from "@/hooks/useDictation";
import { PermissionList } from "./PermissionList";

export function MissingPermissions() {
  const { t } = useTranslation();
  const dictation = useDictation();
  const [open, setOpen] = useState(false);
  const missing =
    dictation.state.available &&
    dictation.state.permissions.some((permission) => permission.status !== "granted");

  useEffect(() => {
    if (missing) setOpen(true);
  }, [missing]);

  return (
    <MessageDialog
      open={open}
      title={t(missing ? "dictation.permissions.title" : "dictation.permissions.readyTitle")}
      description={t(
        missing ? "dictation.permissions.description" : "dictation.permissions.readyDescription",
      )}
      actions={
        missing ? (
          <Button variant="ghost" onClick={() => setOpen(false)}>
            {t("dictation.permissions.later")}
          </Button>
        ) : (
          <Button onClick={() => setOpen(false)}>{t("dictation.permissions.done")}</Button>
        )
      }
    >
      <PermissionList />
    </MessageDialog>
  );
}
