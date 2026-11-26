import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { CONFIRM_DESTRUCTIVE, MessageDialog } from "@/components/shared/MessageDialog";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { useDictation } from "@/hooks/useDictation";
import type { SettingsPanelModel } from "@/hooks/useSettings";
import { resolveAppBehaviorFlags } from "@/lib/appBehavior";
import {
  MODEL_UNLOAD_ALWAYS,
  MODEL_UNLOAD_IMMEDIATE,
  buildModelUnloadChoices,
  modelUnloadChoiceValue,
  parseModelUnloadChoice,
  resolveOverlayPosition,
  resolveShowOverlay,
  type OverlayPosition,
} from "@/lib/overlay";
import { showsConflictNoticeSetting } from "@/lib/platformCapabilities";
import { describeProblem } from "@/lib/problem";
import { Choice } from "./Choice";
import { Group } from "./Group";
import { HistorySettings } from "./HistorySettings";
import { Row } from "./Row";

const SECONDS_PER_MINUTE = 60;

function ApplicationBehavior() {
  const { t } = useTranslation();
  const {
    state,
    actions,
    keepModelLoadedChoicesSecs,
    initialShortcutSharedNotice,
    initialShowOverlay,
    initialOverlayPosition,
    overlayPositions,
    initialStartHidden,
    initialLaunchAtLogin,
    initialShowTrayIcon,
  } = useDictation();
  const { settings } = state;

  const appBehavior = resolveAppBehaviorFlags(settings, {
    startHidden: initialStartHidden,
    launchAtLogin: initialLaunchAtLogin,
    showTrayIcon: initialShowTrayIcon,
  });

  const fail = (error: unknown) => toast.error(describeProblem(error));
  const report = (promise: Promise<unknown>) => promise.catch(fail);
  const showConflictNotice = Boolean(settings) && showsConflictNoticeSetting(state.capabilities);

  const showOverlay = resolveShowOverlay(settings?.showOverlay, initialShowOverlay);
  const overlayPosition = resolveOverlayPosition(settings?.overlayPosition, initialOverlayPosition);

  const keepValue = modelUnloadChoiceValue(settings?.modelIdleUnloadSecs);
  const keepChoices = buildModelUnloadChoices(keepModelLoadedChoicesSecs, keepValue);

  return (
    <Group title={t("settings.groups.application")}>
      <Row
        key="app:start-hidden"
        title={t("settings.advanced.app.startHidden.title")}
        description={t("settings.advanced.app.startHidden.description")}
      >
        <Switch
          aria-label={t("settings.advanced.app.startHidden.title")}
          checked={appBehavior.startHidden}
          disabled={!settings}
          onCheckedChange={(startHidden) => void report(actions.update({ startHidden }))}
        />
      </Row>
      <Row
        key="app:launch-at-login"
        title={t("settings.advanced.app.launchAtLogin.title")}
        description={t("settings.advanced.app.launchAtLogin.description")}
      >
        <Switch
          aria-label={t("settings.advanced.app.launchAtLogin.title")}
          checked={appBehavior.launchAtLogin}
          disabled={!settings}
          onCheckedChange={(launchAtLogin) => void report(actions.update({ launchAtLogin }))}
        />
      </Row>
      <Row
        key="app:tray-icon"
        title={t("settings.advanced.app.showTrayIcon.title")}
        description={t("settings.advanced.app.showTrayIcon.description")}
      >
        <Switch
          aria-label={t("settings.advanced.app.showTrayIcon.title")}
          checked={appBehavior.showTrayIcon}
          disabled={!settings}
          onCheckedChange={(showTrayIcon) => void report(actions.update({ showTrayIcon }))}
        />
      </Row>
      {showConflictNotice && settings && (
        <Row
          key="app:shared-notice"
          title={t("settings.dictation.sharedNotice.title")}
          description={t("settings.dictation.sharedNotice.description")}
        >
          <Switch
            aria-label={t("settings.dictation.sharedNotice.title")}
            checked={settings.shortcutSharedNotice ?? initialShortcutSharedNotice}
            onCheckedChange={(shortcutSharedNotice) =>
              void report(actions.update({ shortcutSharedNotice }))
            }
          />
        </Row>
      )}
      {settings && (
        <Row
          key="app:overlay"
          title={t("settings.advanced.app.overlay.title")}
          description={t("settings.advanced.app.overlay.description")}
        >
          <Switch
            aria-label={t("settings.advanced.app.overlay.title")}
            checked={showOverlay}
            onCheckedChange={(next) => void report(actions.update({ showOverlay: next }))}
          />
        </Row>
      )}
      {settings && showOverlay && (
        <Row
          key="app:overlay-position"
          title={t("settings.advanced.app.overlayPosition.title")}
          description={t("settings.advanced.app.overlayPosition.description")}
        >
          <Choice<OverlayPosition>
            label={t("settings.advanced.app.overlayPosition.title")}
            value={overlayPosition}
            options={overlayPositions.map((position) => ({
              value: position,
              label: t(`settings.advanced.app.overlayPosition.options.${position}`),
            }))}
            onValueChange={(next) => void report(actions.update({ overlayPosition: next }))}
          />
        </Row>
      )}
      {settings && (
        <Row
          key="app:unload-model"
          title={t("settings.advanced.app.unloadModel.title")}
          description={t("settings.advanced.app.unloadModel.description")}
        >
          <Choice
            label={t("settings.advanced.app.unloadModel.title")}
            value={keepValue}
            options={keepChoices.map((value) => ({
              value,
              label:
                value === MODEL_UNLOAD_ALWAYS
                  ? t("settings.models.keep.always")
                  : value === MODEL_UNLOAD_IMMEDIATE
                    ? t("settings.models.keep.immediate")
                    : t("settings.models.keep.idleMinutes", {
                        count: Number(value) / SECONDS_PER_MINUTE,
                      }),
            }))}
            onValueChange={(value) => {
              actions.update({ modelIdleUnloadSecs: parseModelUnloadChoice(value) }).catch(fail);
            }}
          />
        </Row>
      )}
    </Group>
  );
}

export function Advanced({ actions }: SettingsPanelModel) {
  const { t } = useTranslation();
  const [isConfirmingReset, setIsConfirmingReset] = useState(false);

  return (
    <>
      <ApplicationBehavior />
      <HistorySettings />
      <Group title={t("settings.groups.reset")}>
        <Row title={t("settings.reset.title")} description={t("settings.reset.description")}>
          <Button variant="outline" size="sm" onClick={() => setIsConfirmingReset(true)}>
            {t("settings.reset.action")}
          </Button>
        </Row>
      </Group>
      <MessageDialog
        open={isConfirmingReset}
        onDismiss={() => setIsConfirmingReset(false)}
        title={t("settings.reset.confirmTitle")}
        description={t("settings.reset.confirmDescription")}
        actions={
          <>
            <Button variant="outline" onClick={() => setIsConfirmingReset(false)}>
              {t("settings.reset.cancel")}
            </Button>
            <Button
              variant="destructive"
              className={CONFIRM_DESTRUCTIVE}
              onClick={() => {
                actions.restoreDefaults();
                setIsConfirmingReset(false);
              }}
            >
              {t("settings.reset.confirm")}
            </Button>
          </>
        }
      />
    </>
  );
}
