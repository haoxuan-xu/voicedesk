import { useState } from "react";
import { HugeiconsIcon } from "@hugeicons/react";
import { Delete02Icon, FolderImportIcon } from "@hugeicons/core-free-icons";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { ModelCompatibilityNotice } from "@/components/dictation/ModelCompatibilityNotice";
import { CONFIRM_DESTRUCTIVE, MessageDialog } from "@/components/shared/MessageDialog";
import { ROW } from "@/components/shared/RowList";
import { Status } from "@/components/shared/Status";
import { Button } from "@/components/ui/button";
import { Item, ItemActions, ItemContent, ItemDescription, ItemTitle } from "@/components/ui/item";
import { useDictation } from "@/hooks/useDictation";
import { cloudProviderSavedConfig, effectiveSecretForConfig } from "@/lib/cloudAsr";
import {
  checkModelLanguages,
  displayModelName,
  formatModelSize,
  formatTransferSize,
  groupModels,
  megabytes,
  modelActionState,
  resolveModelImportFailure,
} from "@/lib/models";
import { supportsSystemSpeechAssets } from "@/lib/platformCapabilities";
import { describeProblem } from "@/lib/problem";
import { filterFallbacksForPrimary } from "@/lib/recognitionOrder";
import { cn } from "@/lib/utils";
import type { AsrEngineKind, CloudAsrProvider, Model } from "@/services/dictation";
import { Choice } from "./Choice";
import {
  CloudAsrProviderDialog,
  type CloudAsrProviderDialogTarget,
} from "./CloudAsrProviderDialog";
import { Group } from "./Group";
import { OnboardingCloudProvidersGroup } from "./OnboardingCloudProvidersGroup";
import { Row } from "./Row";
import { SystemSpeechAssets } from "./SystemSpeechAssets";

const SECONDS_PER_MINUTE = 60;

export function ModelList({ showOrder: _showOrder = false }: { showOrder?: boolean }) {
  const { t } = useTranslation();
  const { state, actions, keepModelLoadedChoicesSecs } = useDictation();
  const settings = state.settings;
  const languages = settings?.languages ?? [];
  const chosenSystemOrLocalId =
    settings?.engine === "local"
      ? settings.localModel
      : settings?.engine === "system"
        ? (state.models.find((model) => model.providedBySystem)?.id ?? null)
        : null;

  const fail = (error: unknown) => toast.error(describeProblem(error));
  const failImport = (error: unknown, model: Model) => {
    const specific = resolveModelImportFailure(error, model);
    if (!specific) {
      toast.error(describeProblem(error));
      return;
    }
    if (specific.key === "missingFiles") {
      toast.error(
        t("settings.models.import.errors.missingFiles", { files: specific.params?.files ?? "" }),
      );
      return;
    }
    toast.error(t(`settings.models.import.errors.${specific.key}`));
  };
  const [deleting, setDeleting] = useState<Model | null>(null);
  const [providerDialog, setProviderDialog] = useState<CloudAsrProviderDialogTarget>(null);
  const [deletingProviderSecret, setDeletingProviderSecret] = useState<{
    provider: CloudAsrProvider;
    secretKey: string;
  } | null>(null);

  const useLocalOrSystemAsPrimary = (model: Model) => {
    if (!settings) return;
    const nextEngine: AsrEngineKind = model.providedBySystem ? "system" : "local";
    const nextLocalModel = model.providedBySystem ? settings.localModel : model.id;
    const filtered = filterFallbacksForPrimary(
      {
        engine: nextEngine,
        localModel: nextLocalModel,
        cloudAsr: settings.cloudAsr,
      },
      settings.fallbacks,
      state.cloudAsrProviders,
    );
    const base = {
      engine: nextEngine,
      fallbacks: filtered.fallbacks,
    };
    actions.update(model.providedBySystem ? base : { ...base, localModel: model.id }).catch(fail);
  };

  const useCloudProviderAsPrimary = (provider: CloudAsrProvider) => {
    if (!settings) return;
    const savedConfig = cloudProviderSavedConfig(provider.id, settings);
    const secretState = savedConfig
      ? effectiveSecretForConfig(provider, savedConfig.region, savedConfig.endpoint)
      : { hasSecret: false };
    if (!savedConfig?.model.trim() || !secretState.hasSecret) {
      setProviderDialog({ provider, savedConfig, activateAsPrimaryEngine: true });
      return;
    }
    const nextCloudAsr = {
      provider: provider.id,
      model: savedConfig.model,
      region: savedConfig.region,
      endpoint: savedConfig.endpoint,
    };
    const filtered = filterFallbacksForPrimary(
      {
        engine: "cloud",
        localModel: settings.localModel,
        cloudAsr: nextCloudAsr,
      },
      settings.fallbacks,
      state.cloudAsrProviders,
    );
    actions
      .update({
        engine: "cloud",
        fallbacks: filtered.fallbacks,
        cloudAsr: nextCloudAsr,
      })
      .catch(fail);
  };

  const describeModel = (model: Model) => {
    return model.providedBySystem
      ? model.languages.length > 0
        ? t("settings.models.systemDetails", { count: model.languages.length })
        : t("settings.models.providedBySystem")
      : t("settings.models.details", {
          size: megabytes(model.sizeBytes),
          count: model.languages.length,
        });
  };

  const actionsFor = (model: Model) => {
    const action = modelActionState(
      model,
      chosenSystemOrLocalId,
      state.progress[model.id],
      Boolean(state.importing[model.id]),
    );
    if (action.kind === "verifying" || action.kind === "unpacking") {
      return (
        <div className="flex items-center gap-2">
          <span className="text-muted-foreground">
            {action.kind === "verifying"
              ? t("settings.models.progress.verifying")
              : t("settings.models.progress.unpacking")}
          </span>
          <Button
            variant="outline"
            size="sm"
            onClick={() => actions.cancelInstall(model.id).catch(fail)}
          >
            {t("settings.models.cancel")}
          </Button>
        </div>
      );
    }
    if (action.kind === "downloading") {
      return (
        <div className="flex items-center gap-2">
          <span className="w-10 text-right text-muted-foreground tabular-nums">
            {action.percent}%
          </span>
          <Button
            variant="outline"
            size="sm"
            onClick={() => actions.pauseInstall(model.id).catch(fail)}
          >
            {t("settings.models.localSections.pause")}
          </Button>
          <Button
            variant="outline"
            size="sm"
            onClick={() => actions.discardDownload(model.id).catch(fail)}
          >
            {t("settings.models.cancel")}
          </Button>
        </div>
      );
    }
    if (action.kind === "paused") {
      const pausedText =
        action.totalBytes > 0
          ? t("settings.models.localSections.pausedWithBytes", {
              percent: action.percent,
              downloaded: formatTransferSize(action.downloadedBytes),
              total: formatModelSize(action.totalBytes),
            })
          : t("settings.models.localSections.pausedBytesOnly", {
              downloaded: formatTransferSize(action.downloadedBytes),
            });
      return (
        <div className="flex items-center gap-2">
          <span className="text-[12.5px] text-muted-foreground tabular-nums">{pausedText}</span>
          <Button
            variant="outline"
            size="sm"
            onClick={() =>
              actions
                .install(model.id)
                .then((installed) => {
                  if (installed.state === "installed") {
                    toast.success(t("settings.models.installed", { name: model.name }));
                  }
                })
                .catch(fail)
            }
          >
            {t("settings.models.localSections.resume")}
          </Button>
          <Button
            variant="outline"
            size="sm"
            onClick={() => actions.discardDownload(model.id).catch(fail)}
          >
            {t("settings.models.localSections.discard")}
          </Button>
        </div>
      );
    }
    if (action.kind === "importing") {
      return <Status>{t("settings.models.import.importing")}</Status>;
    }
    if (action.kind === "download") {
      return (
        <div className="flex shrink-0 items-center gap-2">
          <Button
            variant="outline"
            size="sm"
            onClick={() =>
              actions
                .importLocal(
                  model.id,
                  t("settings.models.import.dialogTitle", { name: model.name }),
                )
                .then((imported) => {
                  if (imported?.state === "installed") {
                    toast.success(t("settings.models.import.succeeded", { name: model.name }));
                  }
                })
                .catch((error: unknown) => failImport(error, model))
            }
          >
            <HugeiconsIcon icon={FolderImportIcon} strokeWidth={1.6} data-icon="inline-start" />
            {t("settings.models.import.action")}
          </Button>
          <Button
            variant="outline"
            size="sm"
            onClick={() =>
              actions
                .install(model.id)
                .then((installed) => {
                  if (installed.state === "installed") {
                    toast.success(t("settings.models.installed", { name: model.name }));
                  }
                })
                .catch(fail)
            }
          >
            {t("settings.models.download")}
          </Button>
        </div>
      );
    }
    if (action.kind === "inUse") {
      return (
        <div className="flex items-center gap-2">
          {/* The model in use is loaded, and a loaded model cannot be deleted. */}
          <Status>{t("settings.models.inUse")}</Status>
        </div>
      );
    }
    return (
      <div className="flex items-center gap-2">
        <Button
          variant="outline"
          size="sm"
          disabled={!settings}
          onClick={() => useLocalOrSystemAsPrimary(model)}
        >
          {t("settings.models.use")}
        </Button>
        {action.kind === "use" && action.canDelete && (
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label={t("settings.models.delete")}
            className="text-muted-foreground"
            onClick={() => setDeleting(model)}
          >
            <HugeiconsIcon icon={Delete02Icon} strokeWidth={1.5} />
          </Button>
        )}
      </div>
    );
  };

  const keep = settings?.modelIdleUnloadSecs;
  const keepValue = keep == null ? "always" : String(keep);
  const keepChoices = ["always", ...keepModelLoadedChoicesSecs.map(String)];
  if (!keepChoices.includes(keepValue)) keepChoices.push(keepValue);
  const groups = groupModels(state.models.filter((model) => !model.runsInCloud));

  return (
    <>
      {groups.length === 0 && state.cloudAsrProviders.length === 0 ? (
        <Group title={t("settings.groups.speechModels")}>
          <Row
            title={t("settings.models.none.title")}
            description={t("settings.models.none.description")}
          >
            {null}
          </Row>
        </Group>
      ) : (
        <>
          {groups.map((group) => (
            <Group
              key={group.kind}
              title={t(`settings.models.groups.${group.kind}.title`)}
              description={t(`settings.models.groups.${group.kind}.description`)}
            >
              {group.models.map((model) => {
                const issue =
                  model.id === chosenSystemOrLocalId ? checkModelLanguages(model, languages) : null;
                const showSystemAssets =
                  model.providedBySystem && supportsSystemSpeechAssets(state.capabilities);
                if (!issue && !showSystemAssets) {
                  return (
                    <Row
                      key={`model:${model.id}`}
                      title={displayModelName(model, t)}
                      description={describeModel(model)}
                    >
                      {actionsFor(model)}
                    </Row>
                  );
                }
                return (
                  <Item
                    key={`model:${model.id}`}
                    size="sm"
                    className={cn(ROW, "flex-col items-stretch justify-center gap-2.5 py-2.5")}
                  >
                    <div className="flex items-center justify-between gap-3.5">
                      <ItemContent className="gap-0.5">
                        <ItemTitle className="font-normal">{displayModelName(model, t)}</ItemTitle>
                        <ItemDescription className="text-[13px] leading-[18px]">
                          {describeModel(model)}
                        </ItemDescription>
                      </ItemContent>
                      <ItemActions>{actionsFor(model)}</ItemActions>
                    </div>
                    {issue && (
                      <ModelCompatibilityNotice
                        modelName={displayModelName(model, t)}
                        issue={issue}
                      />
                    )}
                    {showSystemAssets && (
                      <SystemSpeechAssets
                        model={model}
                        languages={languages}
                        capabilities={state.capabilities}
                      />
                    )}
                  </Item>
                );
              })}
              {group.kind === "local" && settings && (
                <Row
                  key="setting:keep"
                  title={t("settings.models.keep.title")}
                  description={t("settings.models.keep.description")}
                >
                  <Choice
                    label={t("settings.models.keep.title")}
                    value={keepValue}
                    options={keepChoices.map((value) => ({
                      value,
                      label:
                        value === "always"
                          ? t("settings.models.keep.always")
                          : value === "0"
                            ? t("settings.models.keep.immediate")
                            : t("settings.models.keep.minutes", {
                                count: Number(value) / SECONDS_PER_MINUTE,
                              }),
                    }))}
                    onValueChange={(value) =>
                      actions
                        .update({ modelIdleUnloadSecs: value === "always" ? null : Number(value) })
                        .catch(fail)
                    }
                  />
                </Row>
              )}
              {group.kind === "local" && state.modelsLocation && (
                <Row
                  key="setting:location"
                  title={t("settings.models.location")}
                  description={state.modelsLocation}
                >
                  {null}
                </Row>
              )}
            </Group>
          ))}

          <OnboardingCloudProvidersGroup
            providers={state.cloudAsrProviders}
            settings={settings}
            languages={languages}
            onUse={useCloudProviderAsPrimary}
            onConfigure={(provider) =>
              setProviderDialog({
                provider,
                savedConfig: cloudProviderSavedConfig(provider.id, settings),
                activateAsPrimaryEngine: true,
              })
            }
            onDeleteSecret={(provider, secretKey) =>
              setDeletingProviderSecret({ provider, secretKey })
            }
          />
        </>
      )}

      <CloudAsrProviderDialog
        target={providerDialog}
        onDismiss={() => setProviderDialog(null)}
        onSave={actions.saveCloudAsrProvider}
      />

      <MessageDialog
        open={deleting !== null}
        onDismiss={() => setDeleting(null)}
        title={t("settings.models.deleteConfirm.title", { name: deleting?.name })}
        description={t("settings.models.deleteConfirm.description")}
        actions={
          <>
            <Button variant="outline" onClick={() => setDeleting(null)}>
              {t("settings.models.deleteConfirm.cancel")}
            </Button>
            <Button
              variant="destructive"
              className={CONFIRM_DESTRUCTIVE}
              onClick={() => {
                if (deleting) actions.remove(deleting.id).catch(fail);
                setDeleting(null);
              }}
            >
              {t("settings.models.deleteConfirm.confirm")}
            </Button>
          </>
        }
      />
      <MessageDialog
        open={deletingProviderSecret !== null}
        onDismiss={() => setDeletingProviderSecret(null)}
        title={t("settings.models.secret.removeConfirm.title", {
          name: deletingProviderSecret?.provider.name,
        })}
        description={t("settings.models.secret.removeConfirm.description")}
        actions={
          <>
            <Button variant="outline" onClick={() => setDeletingProviderSecret(null)}>
              {t("settings.models.secret.removeConfirm.cancel")}
            </Button>
            <Button
              variant="destructive"
              className={CONFIRM_DESTRUCTIVE}
              onClick={() => {
                const target = deletingProviderSecret;
                setDeletingProviderSecret(null);
                if (!target) return;
                actions
                  .removeCloudAsrProviderSecret(target.secretKey)
                  .then((removed) => {
                    if (removed) {
                      toast.success(
                        t("settings.models.secret.removed", { name: target.provider.name }),
                      );
                    }
                  })
                  .catch(fail);
              }}
            >
              {t("settings.models.secret.removeConfirm.confirm")}
            </Button>
          </>
        }
      />
    </>
  );
}
