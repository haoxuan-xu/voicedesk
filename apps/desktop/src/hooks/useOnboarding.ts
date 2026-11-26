import { useEffect, useState, useSyncExternalStore } from "react";
import { ONBOARDING_STEPS, type OnboardingStep } from "@/lib/platformCapabilities";
import {
  finishOnboarding,
  isOnboardingDone,
  loadOnboarding,
  subscribeOnboarding,
} from "@/services/onboarding";

export { ONBOARDING_STEPS, type OnboardingStep };

export function useOnboarding(steps: readonly OnboardingStep[] = ONBOARDING_STEPS) {
  const done = useSyncExternalStore(subscribeOnboarding, isOnboardingDone);
  const [loaded, setLoaded] = useState(false);
  const [index, setIndex] = useState(0);

  useEffect(() => {
    void loadOnboarding().then(() => setLoaded(true));
  }, []);

  const current = Math.min(index, steps.length - 1);

  return {
    state: { loaded, done, step: steps[current], index: current, count: steps.length },
    actions: {
      next() {
        if (current + 1 < steps.length) setIndex(current + 1);
        else finishOnboarding();
      },
      back() {
        setIndex(Math.max(0, current - 1));
      },
    },
  };
}
