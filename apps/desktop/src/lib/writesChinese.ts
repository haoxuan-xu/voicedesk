export function writesChinese(tag: string) {
  try {
    const script = new Intl.Locale(tag).maximize().script;
    return script === "Hans" || script === "Hant";
  } catch {
    return false;
  }
}
