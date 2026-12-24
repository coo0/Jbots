import { expect, test } from "nsh/test";
import { installProductLinks, productLink, productService } from "../../../src/jbots/shared/product/productLinks";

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

test("independent services require explicit capabilities and safe public links", () => {
  try {
    for (const home of ["http://example.org", "https://a@example.org", "https://example.org/?x", "https://example.org/#x", "https://example.org/a b"]) {
      installProductLinks(JSON.stringify({ home, remote: true, market: "true" }));
      expect(productLink("home", "fallback")).toBe("");
      expect(productService("remote")).toBe(false);
      expect(productService("market")).toBe(false);
      expect(productService("skills")).toBe(false);
    }
    const phone = "https://services.example.org/apps";
    installProductLinks(JSON.stringify({ account: true, remote: true, phone }));
    expect(productLink("phone")).toBe(phone);
  } finally {
    installProductLinks();
  }
  expect(productService("market")).toBe(true);
});
