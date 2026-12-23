import { describe, expect, it } from "vite-plus/test";

import { failureExcerpt, memberOf, refLabel, sourceRef } from "./memberOutput";

describe("memberOf", () => {
  it("splits a member's prefix from its line", () => {
    expect(memberOf("[billing-api] start failed (exit 101)")).toEqual({
      member: "billing-api",
      rest: "start failed (exit 101)",
    });
  });

  it("keeps compose's own tag inside the member's line", () => {
    expect(memberOf("[storefront] [+] Running 3/3")).toEqual({
      member: "storefront",
      rest: "[+] Running 3/3",
    });
  });

  it("is not fooled by a bare tag or an unprefixed line", () => {
    expect(memberOf("[+] Running 3/3")).toBeNull();
    expect(memberOf("▶ start workspace")).toBeNull();
  });
});

describe("failureExcerpt", () => {
  it("starts at the first error-looking line", () => {
    const lines = [
      "Compiling billing v0.4.0",
      "error[E0425]: cannot find value `invoice_total` in this scope",
      "  --> src/billing.rs:88:17",
      "error: could not compile `billing`",
      "start failed (exit 101)",
    ];
    expect(failureExcerpt(lines)).toEqual(lines.slice(1));
  });

  it("falls back to the tail when nothing looks like an error", () => {
    const lines = ["a", "b", "c", "d", "e", "f", "g", "h"];
    expect(failureExcerpt(lines, 3)).toEqual(["f", "g", "h"]);
  });
});

describe("sourceRef", () => {
  it("finds rustc's arrow", () => {
    expect(
      sourceRef([
        "warning: unused import",
        "  --> src/lib.rs:3:5",
        "error[E0425]: cannot find value `invoice_total` in this scope",
        "  --> src/billing.rs:88:17",
      ]),
    ).toEqual({ file: "src/billing.rs", line: 88 });
  });

  it("finds go's leading location and drops ./", () => {
    expect(sourceRef(["# billing", "./cmd/api/main.go:12:5: undefined: total"])).toEqual({
      file: "cmd/api/main.go",
      line: 12,
    });
  });

  it("reads Windows separators", () => {
    expect(sourceRef(["error: invoice_total is missing", " --> src\\billing.rs:88:17"])).toEqual({
      file: "src/billing.rs",
      line: 88,
    });
    expect(sourceRef([".\\cmd\\api\\main.go:12:5: undefined: total"])).toEqual({
      file: "cmd/api/main.go",
      line: 12,
    });
    expect(
      sourceRef([
        "error: failed to run custom build command",
        "  --> C:\\Users\\dev\\.cargo\\registry\\build.rs:10:1",
        "  --> ..\\shared\\lib.rs:4:1",
        "  --> \\\\server\\share\\lib.rs:4:1",
      ]),
    ).toBeNull();
  });

  it("maps Sail's mount point to the project", () => {
    expect(
      sourceRef(["PHP Fatal error: Uncaught Error in /var/www/html/app/Models/User.php:42"]),
    ).toEqual({ file: "app/Models/User.php", line: 42 });
  });

  it("ignores paths outside the project", () => {
    expect(
      sourceRef([
        "error: failed to run custom build command",
        "  --> /home/dev/.cargo/registry/src/openssl-sys/build.rs:10:1",
        "  --> ../shared/lib.rs:4:1",
      ]),
    ).toBeNull();
  });
});

describe("refLabel", () => {
  it("names the file and line", () => {
    expect(refLabel({ file: "src/billing.rs", line: 88 })).toBe("billing.rs:88");
    expect(refLabel({ file: "README.md", line: null })).toBe("README.md");
  });
});
