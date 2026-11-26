export function languageName(tag: string, interfaceLanguage: string) {
  try {
    return (
      new Intl.DisplayNames([interfaceLanguage], {
        type: "language",
        languageDisplay: "standard",
      }).of(tag) ?? tag
    );
  } catch {
    return tag;
  }
}

export function secondaryLanguageName(tag: string, interfaceLanguage: string): string {
  const primary = languageName(tag, interfaceLanguage);
  const english = languageName(tag, "en");
  return english !== primary ? english : tag;
}
