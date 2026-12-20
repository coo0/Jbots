import { expect, test } from "nsh/test";
import { installProductLinks, productLink } from "../src/productLinks";

test("independent desktop links never inherit upstream defaults", () => {
  try {
    for (const raw of ["{}", "null", "{", JSON.stringify({ home: "javascript:void(0)", phone: "  " })]) {
      expect(installProductLinks(raw)).toBe(false);
      for (const key of ["home", "help", "feedback", "repo", "releases", "license", "phone", "atlas"] as const) {
        expect(productLink(key, "upstream")).toBe("");
      }
    }
    expect(installProductLinks(JSON.stringify({ home: "https://example.test/", updates: true }))).toBe(true);
    expect(productLink("home")).toBe("https://example.test/");
    expect(productLink("phone", "upstream")).toBe("");
  } finally {
    installProductLinks();
  }
  expect(productLink("home", "upstream")).toBe("upstream");
});
