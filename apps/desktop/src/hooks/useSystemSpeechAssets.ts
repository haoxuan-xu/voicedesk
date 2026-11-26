import { useCallback, useEffect, useRef, useState } from "react";
import { supportsSystemSpeechAssets } from "@/lib/platformCapabilities";
import { isQuotaFullForLocale, isQuotaFullProblem } from "@/lib/systemSpeechAssets";
import {
  cancelSystemSpeechAssetInstall,
  installSystemSpeechAsset,
  onSystemSpeechAssetProgress,
  querySystemSpeechAssets,
  releaseSystemSpeechAsset,
  type PlatformCapabilities,
  type SystemSpeechAssetInstallOutcome,
  type SystemSpeechAssetProgress,
  type SystemSpeechAssetRelease,
  type SystemSpeechAssets,
} from "@/services/dictation";

export type StartAssetDownloadResult =
  | { kind: "quotaFull" }
  | { kind: "done"; outcome: SystemSpeechAssetInstallOutcome };

const cachedAssetsByKey = new Map<string, SystemSpeechAssets>();

export function useSystemSpeechAssets(
  modelId: string,
  languages: readonly string[],
  capabilities: PlatformCapabilities,
  onError: (error: unknown) => void,
) {
  const enabled = Boolean(modelId) && supportsSystemSpeechAssets(capabilities);
  const languagesKey = languages.join("\0");
  const cacheKey = `${modelId}\0${languagesKey}`;

  const [assets, setAssets] = useState<SystemSpeechAssets | null>(() =>
    enabled ? (cachedAssetsByKey.get(cacheKey) ?? null) : null,
  );
  const [loading, setLoading] = useState(false);
  const [activeDownloads, setActiveDownloads] = useState<
    Record<string, SystemSpeechAssetProgress | null>
  >({});
  const [cancellingLocales, setCancellingLocales] = useState<Record<string, boolean>>({});
  const [releasingLocale, setReleasingLocale] = useState<string | null>(null);
  const requestIdRef = useRef(0);
  const onErrorRef = useRef(onError);
  onErrorRef.current = onError;

  const refresh = useCallback(async () => {
    if (!enabled) return;
    const currentId = ++requestIdRef.current;
    setLoading(true);
    try {
      const next = await querySystemSpeechAssets(modelId, [...languages]);
      cachedAssetsByKey.set(cacheKey, next);
      if (requestIdRef.current === currentId) {
        setAssets(next);
      }
    } catch (error) {
      if (requestIdRef.current === currentId) {
        onErrorRef.current(error);
      }
    } finally {
      if (requestIdRef.current === currentId) {
        setLoading(false);
      }
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [enabled, cacheKey]);

  useEffect(() => {
    if (!enabled) return;
    const cached = cachedAssetsByKey.get(cacheKey);
    if (cached) {
      setAssets(cached);
      return;
    }
    void refresh();
  }, [enabled, cacheKey, refresh]);

  useEffect(() => {
    if (!enabled) return;
    return onSystemSpeechAssetProgress((progress) => {
      if (progress.model !== modelId) return;
      setActiveDownloads((current) => ({ ...current, [progress.locale]: progress }));
    });
  }, [enabled, modelId]);

  const download = useCallback(
    async (locale: string): Promise<StartAssetDownloadResult | null> => {
      if (isQuotaFullForLocale(assets, locale)) {
        return { kind: "quotaFull" };
      }
      setActiveDownloads((current) => ({ ...current, [locale]: null }));
      try {
        const outcome = await installSystemSpeechAsset(modelId, locale);
        return { kind: "done", outcome };
      } catch (error) {
        if (isQuotaFullProblem(error)) {
          return { kind: "quotaFull" };
        }
        onErrorRef.current(error);
        return null;
      } finally {
        setActiveDownloads((current) => {
          const { [locale]: _, ...rest } = current;
          return rest;
        });
        setCancellingLocales((current) => {
          const { [locale]: _, ...rest } = current;
          return rest;
        });
        await refresh();
      }
    },
    [assets, modelId, refresh],
  );

  const cancel = useCallback(async (locale: string) => {
    setCancellingLocales((current) => ({ ...current, [locale]: true }));
    try {
      await cancelSystemSpeechAssetInstall(locale);
    } catch (error) {
      setCancellingLocales((current) => {
        const { [locale]: _, ...rest } = current;
        return rest;
      });
      onErrorRef.current(error);
    }
  }, []);

  const release = useCallback(
    async (locale: string): Promise<SystemSpeechAssetRelease | null> => {
      setReleasingLocale(locale);
      try {
        return await releaseSystemSpeechAsset(modelId, locale);
      } catch (error) {
        onErrorRef.current(error);
        return null;
      } finally {
        setReleasingLocale(null);
        await refresh();
      }
    },
    [modelId, refresh],
  );

  return {
    enabled,
    assets,
    loading,
    activeDownloads,
    cancellingLocales,
    releasingLocale,
    refresh,
    download,
    cancel,
    release,
  };
}
