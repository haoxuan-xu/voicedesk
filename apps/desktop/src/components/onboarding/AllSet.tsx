import { useTranslation } from "react-i18next";
import { Group } from "@/components/settings/Group";
import { Row } from "@/components/settings/Row";
import { useDictation } from "@/hooks/useDictation";
import { DICTATE_SHORTCUT_ID, findHotkeyById } from "@/lib/homeShortcuts";
import { languageName } from "@/lib/languageName";
import { resolveActiveAsrSelection } from "@/lib/models";

export function AllSet() {
  const { t, i18n } = useTranslation();
  const { state } = useDictation();
  const settings = state.settings;
  const hotkey = findHotkeyById(settings?.hotkeys, DICTATE_SHORTCUT_ID) ?? settings?.hotkeys[0];
  const selection = resolveActiveAsrSelection(settings, state.models, state.cloudAsrProviders, t);

  return (
    <div className="flex flex-col gap-3">
      <Group title={t("onboarding.done.hint")}>
        <Row title={t("onboarding.done.languages")}>
          <span className="text-sm text-muted-foreground">
            {(settings?.languages ?? [])
              .map((tag) => languageName(tag, i18n.language))
              .join(t("settings.dictation.languages.separator"))}
          </span>
        </Row>
        <Row title={t("onboarding.done.model")}>
          <span className="text-sm text-muted-foreground">{selection?.name ?? "—"}</span>
        </Row>
        <Row title={t("onboarding.done.shortcut")}>
          <span className="text-sm text-muted-foreground">
            {hotkey ? t(`settings.dictation.shortcut.modes.${hotkey.triggerMode}`) : "—"}
          </span>
        </Row>
      </Group>
    </div>
  );
}
