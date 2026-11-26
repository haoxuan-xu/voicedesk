import { useState, type MouseEvent } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { Group } from "@/components/settings/Group";
import { Row } from "@/components/settings/Row";
import { Status } from "@/components/shared/Status";
import { Button } from "@/components/ui/button";
import { useDictation } from "@/hooks/useDictation";
import { onboardingPermissionCopyKeys } from "@/lib/platformCapabilities";
import { describeProblem } from "@/lib/problem";
import type { PermissionKind } from "@/services/dictation";

export function PermissionList() {
  const { t } = useTranslation();
  const dictation = useDictation();
  const { permissions } = dictation.state;
  const [asked, setAsked] = useState<PermissionKind[]>([]);
  const waiting = permissions.some(
    (permission) => permission.status !== "granted" && asked.includes(permission.kind),
  );

  const request = (event: MouseEvent<HTMLButtonElement>, kind: PermissionKind) => {
    event.currentTarget.blur();
    setAsked((kinds) => [...kinds, kind]);
    dictation.actions
      .requestPermission(kind)
      .catch((error: unknown) => toast.error(describeProblem(error)));
  };

  const permissionCopy = onboardingPermissionCopyKeys(permissions.length);

  return (
    <div className="flex flex-col gap-3">
      <Group title={t(permissionCopy.group)}>
        {permissions.map((permission) => (
          <Row
            key={permission.kind}
            title={t(`onboarding.permissions.${permission.kind}.title`)}
            description={t(`onboarding.permissions.${permission.kind}.description`)}
          >
            {permission.status === "granted" ? (
              <Status>{t("onboarding.permissions.allowed")}</Status>
            ) : (
              <Button size="sm" onClick={(event) => request(event, permission.kind)}>
                {t("onboarding.permissions.allow")}
              </Button>
            )}
          </Row>
        ))}
      </Group>
      {/* Holds its line from the start, so the page does not move when it appears. */}
      <p className="h-5 px-4 text-[13px] text-muted-foreground">
        {waiting && t("onboarding.permissions.turnOn")}
      </p>
    </div>
  );
}
