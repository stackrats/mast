import { describe, expect, it } from "vite-plus/test";

import { levelCounts, lineLevel, logRows } from "./logView";

const line = (message: string, stderr = false) => ({ message, stderr });

describe("log levels", () => {
  it("reads the level from the words, not the stream", () => {
    expect(lineLevel("[2026-12-21] local.ERROR: SQLSTATE[HY000]")).toBe("error");
    expect(lineLevel("PHP Fatal error:  Uncaught TypeError")).toBe("error");
    expect(lineLevel("WARN  Deprecated: strlen(): Passing null")).toBe("warning");
    expect(lineLevel("GET /up 200 3ms")).toBe("info");
  });

  it("ignores colour codes and words inside other words", () => {
    expect(lineLevel("\u001b[31mERROR\u001b[0m boom")).toBe("error");
    expect(lineLevel("errors_total=0 terror warning_count")).toBe("info");
  });

  it("counts each level", () => {
    expect(levelCounts([line("error"), line("warning"), line("ok"), line("ok")])).toEqual({
      error: 1,
      warning: 1,
      info: 2,
    });
  });
});

describe("log rows", () => {
  it("folds a line that repeats into one row with a count", () => {
    const rows = logRows([line("tick"), line("tick"), line("tick"), line("tock")], "all", "");
    expect(rows.map((r) => [r.message, r.count, r.at])).toEqual([
      ["tick", 3, 0],
      ["tock", 1, 3],
    ]);
  });

  it("numbers lines from the start of the stream, not the buffer", () => {
    expect(logRows([line("a"), line("b")], "all", "", 498).map((r) => r.at)).toEqual([498, 499]);
  });

  it("does not fold the same text from different streams", () => {
    expect(logRows([line("x"), line("x", true)], "all", "")).toHaveLength(2);
  });

  it("keeps the chosen level and anything worse", () => {
    const lines = [line("ok"), line("warning: slow"), line("error: down")];
    expect(logRows(lines, "warning", "").map((r) => r.level)).toEqual(["warning", "error"]);
    expect(logRows(lines, "error", "").map((r) => r.level)).toEqual(["error"]);
  });

  it("filters on the text you see, ignoring case and colour", () => {
    const lines = [line("\u001b[32mGET\u001b[0m /checkout"), line("GET /login")];
    expect(logRows(lines, "all", "get /CHECK").map((r) => r.at)).toEqual([0]);
  });

  it("folds repeats that a filter brought together", () => {
    const lines = [line("error: retry"), line("ok"), line("error: retry")];
    expect(logRows(lines, "error", "")).toEqual([
      { at: 0, message: "error: retry", stderr: false, level: "error", count: 2 },
    ]);
  });
});
