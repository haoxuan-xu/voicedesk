export function dictationEventAddsHistory(event: { kind: string; text?: string | null }): boolean {
  return event.kind === "completed" || event.kind === "failed";
}
