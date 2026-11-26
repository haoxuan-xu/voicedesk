import { HugeiconsIcon } from "@hugeicons/react";
import { Delete02Icon, Key01Icon } from "@hugeicons/core-free-icons";
import { useTranslation } from "react-i18next";
import { ModelCompatibilityNotice } from "@/components/dictation/ModelCompatibilityNotice";
import { ROW } from "@/components/shared/RowList";
import { Status } from "@/components/shared/Status";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Item, ItemActions, ItemContent, ItemDescription, ItemTitle } from "@/components/ui/item";
import {
  cloudProviderSavedConfig,
  isCloudProviderActive,
  isCloudProviderConfigured,
  localizedRegionName,
  removableSecretKeyForProvider,
} from "@/lib/cloudAsr";
import { checkModelLanguages } from "@/lib/models";
import { cn } from "@/lib/utils";
import type { CloudAsrProvider, DictationSettings } from "@/services/dictation";
import { Group } from "./Group";

export function OnboardingCloudProvidersGroup({
  providers,
  settings,
  languages,
  onUse,
  onConfigure,
  onDeleteSecret,
}: {
  providers: readonly CloudAsrProvider[];
  settings: DictationSettings | null;
  languages: readonly string[];
  onUse: (provider: CloudAsrProvider) => void;
  onConfigure: (provider: CloudAsrProvider) => void;
  onDeleteSecret: (provider: CloudAsrProvider, secretKey: string) => void;
}) {
  const { t, i18n } = useTranslation();
  if (providers.length === 0) return null;

  const activeProvider =
    settings?.engine === "cloud"
      ? (providers.find((provider) => isCloudProviderActive(provider, settings)) ?? null)
      : null;
  const activeIssue = activeProvider ? checkModelLanguages(activeProvider, languages) : null;

  return (
    <div className="flex flex-col gap-3">
      <Group
        title={t("settings.models.groups.cloud.title")}
        description={t("settings.models.groups.cloud.description")}
      >
        {providers.map((provider) => {
          const savedConfig = cloudProviderSavedConfig(provider.id, settings);
          const configured = isCloudProviderConfigured(provider, settings);
          const inUse = settings?.engine === "cloud" && isCloudProviderActive(provider, settings);
          const removableSecretKey = removableSecretKeyForProvider(provider, settings);
          const region = savedConfig?.region
            ? (provider.regions.find((item) => item.id === savedConfig.region) ?? null)
            : null;
          const details = [
            savedConfig?.model || null,
            region ? localizedRegionName(region, i18n.language) : null,
            provider.languages.length > 0
              ? t("settings.models.languagesCount", { count: provider.languages.length })
              : null,
          ]
            .filter(Boolean)
            .join(" · ");

          return (
            <Item
              key={`provider:${provider.id}`}
              size="sm"
              className={cn(ROW, "flex-col items-stretch justify-center gap-2.5 py-2.5")}
            >
              <div className="flex items-center justify-between gap-3.5">
                <ItemContent className="gap-0.5">
                  <ItemTitle className="flex flex-wrap items-center gap-2 font-normal">
                    <span>{provider.name}</span>
                    <Badge
                      variant="secondary"
                      className={cn(
                        "model-state-badge h-5 px-2 text-[11px]",
                        configured ? "model-state-available" : "model-state-needs-secret",
                      )}
                    >
                      {configured
                        ? t("settings.models.status.available")
                        : t("settings.models.status.needsSecret")}
                    </Badge>
                  </ItemTitle>
                  <ItemDescription className="text-[13px] leading-[18px]">
                    {details}
                  </ItemDescription>
                </ItemContent>
                <ItemActions>
                  <div className="flex shrink-0 items-center gap-2">
                    {inUse ? (
                      <Status>{t("settings.models.inUse")}</Status>
                    ) : configured ? (
                      <Button
                        variant="outline"
                        size="sm"
                        disabled={!settings}
                        onClick={() => onUse(provider)}
                      >
                        {t("settings.models.use")}
                      </Button>
                    ) : null}
                    <Button variant="outline" size="sm" onClick={() => onConfigure(provider)}>
                      <HugeiconsIcon icon={Key01Icon} strokeWidth={1.6} data-icon="inline-start" />
                      {t("settings.models.cloudProvider.configure")}
                    </Button>
                    {removableSecretKey && (
                      <Button
                        variant="ghost"
                        size="icon-sm"
                        aria-label={t("settings.models.secret.remove")}
                        className="text-muted-foreground"
                        onClick={() => onDeleteSecret(provider, removableSecretKey)}
                      >
                        <HugeiconsIcon icon={Delete02Icon} strokeWidth={1.5} />
                      </Button>
                    )}
                  </div>
                </ItemActions>
              </div>
            </Item>
          );
        })}
      </Group>
      {activeProvider && activeIssue && (
        <ModelCompatibilityNotice modelName={activeProvider.name} issue={activeIssue} />
      )}
    </div>
  );
}
