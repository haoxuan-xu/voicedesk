import { useEffect, useRef } from "react";
import { useDictation } from "@/hooks/useDictation";
import { AskSection } from "./AskSection";
import { Correction } from "./Correction";
import { LlmModelList } from "./LlmModelList";
import { Translation } from "./Translation";

export function SmartProcessing() {
  const { state, actions } = useDictation();
  const modelsRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!state.available) return;
    actions.refreshLlmModels().catch(console.error);
    actions.refreshLlmPresets().catch(console.error);
  }, [actions, state.available]);

  const scrollToModels = () => {
    modelsRef.current?.scrollIntoView({ behavior: "smooth", block: "start" });
  };

  return (
    <>
      <Correction onConfigureModels={scrollToModels} />
      <Translation onConfigureModels={scrollToModels} />
      <AskSection onConfigureModels={scrollToModels} />
      <LlmModelList sectionRef={modelsRef} />
    </>
  );
}
