import { expect, test } from "nsh/test";
import { setDesktopProductName, trForLocale } from "../../../src/i18n";

for (const [locale, title] of [
  ["zh-CN", "登录 JBots"], ["zh-TW", "登入 JBots"], ["en-US", "Sign in to JBots"],
] as const) {
  test(`desktop product templates preserve literal content (${locale})`, () => {
    try {
      setDesktopProductName("JBots");
      expect(trForLocale(locale, "signin.productTitle")).toBe(title);
      expect(trForLocale(locale, "shell.about.title")).toContain("JBots");
      expect(trForLocale(locale, "spaces.subtitle")).toContain("JBots");
      const message = trForLocale(locale, "shell.backend.failed", { error: "OpenBitFun.example" });
      expect(message).toContain("JBots");
      expect(message).toContain("OpenBitFun.example");
      expect(trForLocale(locale, "settings.field.commitCoauthor")).toContain("OpenBitFun");
    } finally {
      setDesktopProductName(undefined);
    }
    expect(trForLocale(locale, "product.name")).toBe("OpenBitFun");
    expect(trForLocale(locale, "spaces.subtitle")).toContain("OpenBitFun");
  });
}
