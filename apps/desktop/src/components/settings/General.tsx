import { type IconSvgElement } from "@hugeicons/react";
import { ComputerIcon, Moon02Icon, Sun03Icon } from "@hugeicons/core-free-icons";
import { useTranslation } from "react-i18next";
import { Filter } from "@/components/shared/Filter";
import type { SettingsPanelModel } from "@/hooks/useSettings";
import type { ThemePreference } from "@/services/theme";
import { Group } from "./Group";
import { InterfaceLanguage } from "./InterfaceLanguage";
import { Recording } from "./Recording";
import { Row } from "./Row";

const THEMES: { value: ThemePreference; icon: IconSvgElement }[] = [
  { value: "system", icon: ComputerIcon },
  { value: "light", icon: Sun03Icon },
  { value: "dark", icon: Moon02Icon },
];

export function General(model: SettingsPanelModel) {
  const { t } = useTranslation();

  return (
    <>
      <Group title={t("settings.groups.appearanceAndDisplay")}>
        <InterfaceLanguage {...model} />
        <Row title={t("settings.theme.title")} description={t("settings.theme.description")}>
          <Filter
            aria-label={t("settings.theme.title")}
            value={model.state.theme}
            onValueChange={model.actions.selectTheme}
            options={THEMES.map((theme) => ({
              ...theme,
              label: t(`settings.theme.${theme.value}`),
            }))}
          />
        </Row>
      </Group>
      <Recording />
    </>
  );
}
