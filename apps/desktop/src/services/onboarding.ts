import { load, type Store } from "@tauri-apps/plugin-store";

const KEY = "onboardingDone";

let store: Store | undefined;
let done = false;
let loading: Promise<void> | undefined;
const listeners = new Set<() => void>();

export function loadOnboarding() {
  loading ??= (async () => {
    try {
      store = await load("settings.json");
      done = (await store.get(KEY)) === true;
    } catch (error) {
      console.error(error);
    }
  })();
  return loading;
}

export function isOnboardingDone() {
  return done;
}

export function finishOnboarding() {
  done = true;
  store?.set(KEY, true).catch(console.error);
  for (const listener of listeners) listener();
}

export function subscribeOnboarding(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
