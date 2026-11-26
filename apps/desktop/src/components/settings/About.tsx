import { useTranslation } from "react-i18next";
import type { SettingsPanelModel } from "@/hooks/useSettings";
import { Group } from "./Group";
import { Row } from "./Row";

export function About({ state }: SettingsPanelModel) {
  const { t } = useTranslation();

  return (
    <Group title={t("settings.groups.application")}>
      <Row title={t("settings.version.title")}>
        <span className="text-muted-foreground tabular-nums select-text">{state.version}</span>
      </Row>
    </Group>
  );
}
