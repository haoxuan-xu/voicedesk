import { useEffect, useRef, useState } from "react";
import { describeProblem, isProblem } from "@/lib/problem";
import {
  summarizeSystemTranslationPairs,
  type SystemTranslationPairNotice,
} from "@/lib/translation";
import { checkSystemTranslationPairs } from "@/services/dictation";
import { onWindowFocused } from "@/services/window";

export type SystemTranslationStatus =
  | SystemTranslationPairNotice
  | { kind: "problem"; message: string }
  | null;

export function useSystemTranslationPairs(
  enabled: boolean,
  sourceLanguages: readonly string[],
  targetLanguage: string | null,
): SystemTranslationStatus {
  const [status, setStatus] = useState<SystemTranslationStatus>(null);
  const requestIdRef = useRef(0);
  const sourcesKey = sourceLanguages.join("\0");

  useEffect(() => {
    const token = ++requestIdRef.current;
    if (!enabled || !targetLanguage || !sourcesKey) {
      setStatus(null);
      return;
    }
    const sources = sourcesKey.split("\0");
    const run = () => {
      checkSystemTranslationPairs(sources, targetLanguage)
        .then((pairs) => {
          if (requestIdRef.current !== token) return;
          setStatus(summarizeSystemTranslationPairs(pairs));
        })
        .catch((error: unknown) => {
          if (requestIdRef.current !== token) return;
          if (isProblem(error)) {
            setStatus({ kind: "problem", message: describeProblem(error) });
          } else {
            console.error(error);
            setStatus(null);
          }
        });
    };
    run();
    return onWindowFocused(run);
  }, [enabled, sourcesKey, targetLanguage]);

  return enabled ? status : null;
}
