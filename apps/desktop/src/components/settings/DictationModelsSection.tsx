import { useCallback, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { ROW } from "@/components/shared/RowList";
import { Item } from "@/components/ui/item";
import { useDictation } from "@/hooks/useDictation";
import { useSystemSpeechAssets } from "@/hooks/useSystemSpeechAssets";
import { cloudProviderSavedConfig, effectiveSecretForConfig } from "@/lib/cloudAsr";
import {
  buildFallbackEngineStepOptions,
  buildFallbackEntryViews,
  buildFallbackModelChoices,
  type FallbackContext,
  type FallbackEntryView,
} from "@/lib/fallbackCandidates";
import {
  buildPrimaryEngineOptions,
  displayModelName,
  type EngineUnavailableReason,
} from "@/lib/models";
import { supportsSystemSpeechAssets } from "@/lib/platformCapabilities";
import { describeProblem } from "@/lib/problem";
import {
  addFallbackEntry,
  filterFallbacksForPrimary,
  moveFallbackAt,
  removeFallbackAt,
} from "@/lib/recognitionOrder";
import { MINIMUM_SYSTEM_HELPER_MACOS_VERSION } from "@/lib/systemHelpers";
import { cn } from "@/lib/utils";
import type { AsrEngineKind, CloudAsrProvider, Model, SavedFallback } from "@/services/dictation";
import { Choice } from "./Choice";
import {
  CloudAsrProviderDialog,
  type CloudAsrProviderDialogTarget,
} from "./CloudAsrProviderDialog";
import { buildCloudProviderRows } from "./dictationModelRows";
import { FallbackEnginesSection } from "./FallbackEnginesSection";
import { Group } from "./Group";
import { LocalSpeechModelsPanel } from "./LocalSpeechModelsPanel";
import { ModelCatalogList } from "./ModelCatalogList";
import { Row } from "./Row";
import { SystemSpeechAssetsPanel } from "./SystemSpeechAssetsPanel";

export function DictationModelsSection() {
  const { t, i18n } = useTranslation();
  const { state, actions } = useDictation();
  const settings = state.settings;
  const activeEngine = settings?.engine ?? null;
  const chosenLocalModel = settings?.localModel ?? null;
  const userLanguages = settings?.languages ?? [];
  const fallbacks = settings?.fallbacks ?? [];

  const [fallbackSwitchOpen, setFallbackSwitchOpen] = useState(false);
  const [providerDialog, setProviderDialog] = useState<CloudAsrProviderDialogTarget>(null);

  const fail = useCallback((error: unknown) => {
    toast.error(describeProblem(error));
  }, []);

  const systemModel = state.models.find((model) => model.providedBySystem) ?? null;
  const systemCatalogLanguages = useMemo(() => systemModel?.languages ?? [], [systemModel]);
  const systemAssetsSupported = supportsSystemSpeechAssets(state.capabilities);
  const systemAssetsController = useSystemSpeechAssets(
    systemModel?.id ?? "",
    systemCatalogLanguages,
    state.capabilities,
    fail,
  );
  const systemAssetsAvailable =
    systemModel && systemAssetsSupported
      ? (systemAssetsController.assets?.available ?? null)
      : null;

  const primaryProviderOptions = buildPrimaryEngineOptions(
    state.models,
    state.cloudAsrProviders,
    systemAssetsSupported,
    systemAssetsAvailable,
  );

  const fallbackEnabled = fallbackSwitchOpen || fallbacks.length > 0;
  const fallbackContext: FallbackContext | null = settings
    ? {
        settings,
        models: state.models,
        cloudProviders: state.cloudAsrProviders,
        supportsSystemAssets: systemAssetsSupported,
        systemAssetsAvailable,
        locale: i18n.language,
      }
    : null;
  const fallbackLabels = {
    engineNames: {
      system: t("settings.models.engine.options.system"),
      local: t("settings.models.engine.options.local"),
      cloud: t("settings.models.engine.options.cloud"),
    },
    engineTags: {
      system: t("settings.models.kind.system"),
      local: t("settings.models.kind.local"),
      cloud: t("settings.models.kind.cloud"),
    },
  };
  const fallbackEntries = fallbackContext
    ? buildFallbackEntryViews(fallbackContext, fallbackLabels)
    : [];
  const fallbackEngineOptions = fallbackContext
    ? buildFallbackEngineStepOptions(fallbackContext)
    : [];
  const fallbackLocalChoices = fallbackContext
    ? buildFallbackModelChoices("local", fallbackContext)
    : [];
  const fallbackCloudChoices = fallbackContext
    ? buildFallbackModelChoices("cloud", fallbackContext)
    : [];

  const formatSourceReason = (reason: EngineUnavailableReason) =>
    t(`settings.models.engine.unavailable.${reason}`, {
      version: MINIMUM_SYSTEM_HELPER_MACOS_VERSION,
    });

  const handlePrimarySourceChange = (nextKind: AsrEngineKind) => {
    if (!settings) return;
    const filtered = filterFallbacksForPrimary(
      {
        engine: nextKind,
        localModel: settings.localModel,
        cloudAsr: settings.cloudAsr,
      },
      settings.fallbacks,
      state.cloudAsrProviders,
    );
    if (settings.engine === nextKind && !filtered.removedFromFallbacks) return;
    actions
      .update({
        engine: nextKind,
        fallbacks: filtered.fallbacks,
      })
      .then(() => {
        if (nextKind === "system") {
          void systemAssetsController.refresh();
        }
        if (filtered.removedFromFallbacks) {
          if (filtered.fallbacks.length === 0) {
            setFallbackSwitchOpen(false);
          }
          toast.info(t("settings.models.fallback.removedOnPrimaryChange"));
        }
      })
      .catch(fail);
  };

  const activateLocalModel = (model: Model) => {
    if (!settings) return;
    const filtered = filterFallbacksForPrimary(
      {
        engine: "local",
        localModel: model.id,
        cloudAsr: settings.cloudAsr,
      },
      settings.fallbacks,
      state.cloudAsrProviders,
    );
    actions
      .update({
        engine: "local",
        localModel: model.id,
        fallbacks: filtered.fallbacks,
      })
      .then(() => {
        if (filtered.removedFromFallbacks) {
          if (filtered.fallbacks.length === 0) {
            setFallbackSwitchOpen(false);
          }
          toast.info(t("settings.models.fallback.removedOnPrimaryChange"));
        }
      })
      .catch(fail);
  };

  const startDownloadAndUse = (model: Model) => {
    actions
      .install(model.id, { activateAsPrimary: true })
      .then((installed) => {
        if (installed.state === "installed") {
          toast.success(t("settings.models.installed", { name: displayModelName(model, t) }));
        }
      })
      .catch(fail);
  };

  const deleteLocalModel = (model: Model) => {
    const name = displayModelName(model, t);
    const isChosenLocal = settings?.localModel === model.id;

    const run = async () => {
      if (settings && isChosenLocal) {
        await actions.update({ localModel: null });
      }
      try {
        await actions.remove(model.id);
        toast.success(t("settings.models.inlineDelete.deleted", { name }));
      } catch (error) {
        if (settings && isChosenLocal) {
          await actions.update({ localModel: settings.localModel }).catch(() => {});
        }
        fail(error);
      }
    };
    void run().catch(fail);
  };

  const activateCloudProvider = (provider: CloudAsrProvider) => {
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
        cloudAsr: nextCloudAsr,
        fallbacks: filtered.fallbacks,
      })
      .then(() => {
        if (filtered.removedFromFallbacks) {
          if (filtered.fallbacks.length === 0) {
            setFallbackSwitchOpen(false);
          }
          toast.info(t("settings.models.fallback.removedOnPrimaryChange"));
        }
      })
      .catch(fail);
  };

  const handleFallbackToggle = (checked: boolean) => {
    if (checked) {
      setFallbackSwitchOpen(true);
      return;
    }
    setFallbackSwitchOpen(false);
    if (fallbacks.length > 0) {
      actions.update({ fallbacks: [] }).catch(fail);
    }
  };

  const handleFallbackAdd = (entry: SavedFallback) => {
    if (!settings) return;
    const next = addFallbackEntry(settings, entry, state.cloudAsrProviders);
    if (!next) return;
    actions.update({ fallbacks: next }).catch(fail);
  };

  const handleFallbackMove = (entry: FallbackEntryView, direction: "up" | "down") => {
    if (!settings) return;
    const next = moveFallbackAt(settings.fallbacks, entry.index, direction);
    if (!next) return;
    actions.update({ fallbacks: next }).catch(fail);
  };

  const handleFallbackRemove = (entry: FallbackEntryView) => {
    if (!settings) return;
    const next = removeFallbackAt(settings.fallbacks, entry.index);
    if (!next) return;
    actions.update({ fallbacks: next }).catch(fail);
  };

  const cloudRows = buildCloudProviderRows({
    providers: state.cloudAsrProviders,
    settings,
    locale: i18n.language,
    t,
    onConfigure: (provider) =>
      setProviderDialog({
        provider,
        savedConfig: cloudProviderSavedConfig(provider.id, settings),
        activateAsPrimaryEngine: activeEngine === "cloud" || activeEngine === null,
      }),
    onActivateProvider: activateCloudProvider,
    onRemoveSecret: (provider, secretKey) => {
      actions
        .removeCloudAsrProviderSecret(secretKey)
        .then((removed) => {
          if (removed) {
            toast.success(t("settings.models.secret.removed", { name: provider.name }));
          }
        })
        .catch(fail);
    },
  });

  const primaryChoiceOptions = primaryProviderOptions.map((option) => ({
    value: option.kind,
    label: t(`settings.models.engine.options.${option.kind}`),
    description: option.unavailableReason
      ? formatSourceReason(option.unavailableReason)
      : t(`settings.models.engine.optionDescriptions.${option.kind}`),
    disabled: !option.available,
  }));

  const activeGroupTitle =
    activeEngine === "local"
      ? t("settings.models.engine.options.local")
      : activeEngine === "system"
        ? t("settings.models.systemAssets.title")
        : activeEngine === "cloud"
          ? t("settings.models.engine.options.cloud")
          : null;

  const systemAssetsHint =
    activeEngine === "system"
      ? systemAssetsController.assets?.available &&
        systemAssetsController.assets.maxReservedLocales > 0
        ? t("settings.models.systemAssets.managedNoteWithSlots", {
            used: systemAssetsController.assets.reservedLocales.length,
            max: systemAssetsController.assets.maxReservedLocales,
          })
        : t("settings.models.systemAssets.managedNote")
      : undefined;

  const systemFirstLanguageNote =
    activeEngine === "system" ? t("settings.models.systemAssets.firstLanguageOnly") : undefined;

  return (
    <>
      <Group title={t("settings.groups.primaryRecognition")}>
        <Row
          key="dictation:provider"
          title={t("settings.models.engine.title")}
          description={t("settings.models.engine.description")}
        >
          <Choice
            label={t("settings.models.engine.title")}
            value={activeEngine ?? ""}
            placeholder={t("settings.models.engine.placeholder")}
            options={primaryChoiceOptions}
            onValueChange={(value) => {
              if (value === "system" || value === "local" || value === "cloud") {
                handlePrimarySourceChange(value);
              }
            }}
          />
        </Row>
      </Group>

      {/* Kept as one persistent card and row key so switching providers updates content in place
          without unmounting animations or jumping the fallback card below. */}
      {activeGroupTitle && (
        <Group
          title={activeGroupTitle}
          titleHint={systemAssetsHint}
          description={systemFirstLanguageNote}
        >
          <Item
            key="dictation:provider-content"
            size="sm"
            className={cn(ROW, "block min-h-44 p-0")}
          >
            {activeEngine === "local" && (
              <LocalSpeechModelsPanel
                models={state.models}
                chosenId={chosenLocalModel}
                hasSettings={Boolean(settings)}
                userLanguages={userLanguages}
                progressById={state.progress}
                importingById={state.importing}
                onActivate={activateLocalModel}
                onDownload={startDownloadAndUse}
                onPause={(modelId) => actions.pauseInstall(modelId).catch(fail)}
                onCancel={(modelId) => actions.discardDownload(modelId).catch(fail)}
                onDiscard={(modelId) => actions.discardDownload(modelId).catch(fail)}
                onDelete={deleteLocalModel}
              />
            )}
            {activeEngine === "system" && (
              <SystemSpeechAssetsPanel
                embedded
                controller={systemAssetsController}
                languages={systemCatalogLanguages}
              />
            )}
            {activeEngine === "cloud" && (
              <ModelCatalogList
                embedded
                rows={cloudRows}
                searchPlaceholder={t("settings.models.cloudProvider.searchPlaceholder")}
                emptyText={t("settings.models.emptyEngine.cloud")}
                noMatchText={t("settings.models.cloudProvider.noSearchResults")}
              />
            )}
          </Item>
        </Group>
      )}

      {settings && (
        <FallbackEnginesSection
          enabled={fallbackEnabled}
          entries={fallbackEntries}
          engineOptions={fallbackEngineOptions}
          localModelChoices={fallbackLocalChoices}
          cloudModelChoices={fallbackCloudChoices}
          onToggle={handleFallbackToggle}
          onAdd={handleFallbackAdd}
          onMove={handleFallbackMove}
          onRemove={handleFallbackRemove}
        />
      )}

      <CloudAsrProviderDialog
        target={providerDialog}
        onDismiss={() => setProviderDialog(null)}
        onSave={actions.saveCloudAsrProvider}
      />
    </>
  );
}
