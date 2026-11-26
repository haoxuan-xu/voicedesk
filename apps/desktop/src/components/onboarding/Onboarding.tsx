import { Trans, useTranslation } from "react-i18next";
import { toast } from "sonner";
import { DictationLanguages } from "@/components/dictation/DictationLanguages";
import { PermissionList } from "@/components/dictation/PermissionList";
import { Group } from "@/components/settings/Group";
import { InterfaceLanguage } from "@/components/settings/InterfaceLanguage";
import { ModelList } from "@/components/settings/Models";
import { BrandMark } from "@/components/shared/BrandMark";
import { HotkeyKeys } from "@/components/shared/HotkeyKeys";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { useDictation } from "@/hooks/useDictation";
import { useOnboarding } from "@/hooks/useOnboarding";
import { useSettings } from "@/hooks/useSettings";
import { DICTATE_SHORTCUT_ID, findHotkeyById } from "@/lib/homeShortcuts";
import { hasAnyReadySpeechOption, resolveActiveAsrSelection } from "@/lib/models";
import {
  availableTriggerModes,
  canSelectTriggerMode,
  onboardingPermissionCopyKeys,
  onboardingSteps,
  showsGlobeEmojiHint,
  showsShortcutLimitationNotice,
} from "@/lib/platformCapabilities";
import { upsertHotkey } from "@/lib/translation";
import { cn } from "@/lib/utils";
import { AllSet } from "./AllSet";
import { DemoSteps } from "./DemoSteps";
import { TriggerModes } from "./TriggerModes";
import { TryIt } from "./TryIt";
import { describeProblem } from "@/lib/problem";

export function Onboarding() {
  const { t } = useTranslation();
  const dictation = useDictation();
  const { settings, models, cloudAsrProviders, permissions, progress, capabilities } =
    dictation.state;
  const onboarding = useOnboarding(onboardingSteps(capabilities));
  const settingsPanel = useSettings();
  const { step, index, count } = onboarding.state;
  const hotkey = findHotkeyById(settings?.hotkeys, DICTATE_SHORTCUT_ID) ?? settings?.hotkeys[0];
  const permissionCount = capabilities.requiredPermissions.length;
  const permissionCopy = onboardingPermissionCopyKeys(permissionCount);

  const downloading = Object.keys(progress).length > 0;
  const activeSelection = resolveActiveAsrSelection(settings, models, cloudAsrProviders, t);

  const canContinue = {
    language: Boolean(settings?.languages.length),
    permissions: permissions.every((permission) => permission.status === "granted"),
    shortcut: Boolean(hotkey),
    model: Boolean(activeSelection?.ready) || downloading,
    try: true,
    done: true,
  }[step];
  const missing = step === "try" || step === "done" ? null : step;

  return (
    <div className="flex h-dvh min-h-[600px] min-w-[800px] flex-col bg-background">
      <ScrollArea className="min-h-0 flex-1">
        {/* Starts below the window's buttons, which sit over the page. */}
        <div className="mx-auto flex w-full max-w-xl flex-col gap-6 px-6 pt-16 pb-6">
          <div className="flex items-center gap-1.5" aria-label={`${index + 1} / ${count}`}>
            {Array.from({ length: count }, (_, at) => (
              <span
                key={at}
                className={cn(
                  "h-1.5 rounded-full transition-[width,background-color] duration-200",
                  at === index ? "w-6 bg-primary" : "w-1.5 bg-foreground/15",
                )}
              />
            ))}
          </div>
          <div className="flex items-start gap-4">
            {step === "language" && <BrandMark />}
            <div className="flex min-w-0 flex-col gap-1.5">
              <h1 className="text-[24px] font-bold tracking-[-0.035em]">
                {step === "permissions" ? t(permissionCopy.title) : t(`onboarding.${step}.title`)}
              </h1>
              {/* Two lines tall in every language, so a step's content starts at the same
                  height whatever the language of the interface. */}
              <p className="line-clamp-2 min-h-[2lh] text-muted-foreground">
                {step === "done" && hotkey ? (
                  <Trans
                    i18nKey="onboarding.done.description"
                    components={{ keys: <HotkeyKeys hotkey={hotkey} /> }}
                  />
                ) : step === "permissions" ? (
                  t(permissionCopy.description)
                ) : (
                  t(`onboarding.${step}.description`)
                )}
              </p>
            </div>
          </div>

          {step === "language" && (
            <Group title={t("settings.groups.language")}>
              <InterfaceLanguage {...settingsPanel} />
              <DictationLanguages />
            </Group>
          )}

          {step === "permissions" && <PermissionList />}

          {step === "shortcut" && settings && hotkey && (
            <>
              <TriggerModes
                modes={availableTriggerModes(dictation.triggerModes, hotkey, capabilities)}
                value={hotkey.triggerMode}
                onValueChange={(triggerMode) => {
                  if (!canSelectTriggerMode(triggerMode, hotkey, capabilities)) return;
                  dictation.actions
                    .update({
                      hotkeys: upsertHotkey(settings.hotkeys, { ...hotkey, triggerMode }),
                    })
                    .catch((error: unknown) => toast.error(describeProblem(error)));
                }}
              />
              {/* Under the ways to start, so the card starts where every step's card does; the
                  hint holds its line whether or not it shows, so nothing moves when it does. */}
              <div className="flex flex-col gap-2">
                <DemoSteps hotkey={hotkey} />
                <p className="min-h-4 px-1 text-xs text-muted-foreground/80">
                  {showsGlobeEmojiHint(hotkey, capabilities)
                    ? t("settings.dictation.shortcut.emoji")
                    : showsShortcutLimitationNotice(capabilities)
                      ? t("onboarding.shortcut.portalHint")
                      : null}
                </p>
              </div>
            </>
          )}

          {step === "model" && (
            <div className="flex flex-col gap-3">
              <div className="flex flex-col gap-6">
                <ModelList showOrder={false} />
              </div>
              <p className="h-5 px-4 text-[13px] text-muted-foreground">
                {downloading && t("onboarding.model.downloading")}
              </p>
            </div>
          )}

          {step === "try" && hotkey && <TryIt hotkey={hotkey} />}

          {step === "done" && <AllSet />}
        </div>
      </ScrollArea>
      {/* In the same place on every step, whatever the step holds above it. */}
      <footer className="mx-auto flex w-full max-w-xl items-center justify-end gap-2 px-6 pt-3 pb-8">
        {/* Why the step cannot be left yet, beside the button that waits for it. */}
        {!canContinue && missing && (
          <p className="mr-auto text-sm text-muted-foreground">
            {missing === "model" && hasAnyReadySpeechOption(models, cloudAsrProviders, settings)
              ? t("onboarding.model.missingChoose")
              : missing === "permissions"
                ? t(permissionCopy.missing)
                : t(`onboarding.${missing}.missing`)}
          </p>
        )}
        {index > 0 && (
          <Button variant="ghost" onClick={onboarding.actions.back}>
            {t("onboarding.back")}
          </Button>
        )}
        <Button disabled={!canContinue} onClick={onboarding.actions.next}>
          {index + 1 < count ? t("onboarding.continue") : t("onboarding.finish")}
        </Button>
      </footer>
    </div>
  );
}
