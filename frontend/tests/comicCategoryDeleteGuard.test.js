import { describe, it, expect } from "vitest";
import { isProtectedComicCategory } from "../src/comicCategoryDeleteGuard";

describe("isProtectedComicCategory", () => {
  it("만화 루트와 루트 바로 아래 번호_장르만 막는다", () => {
    for (const category of ["", ".", "/", "./", "1_웹툰", "0_trash", "12_미분류", "./1_웹툰", "1_웹툰/", "1_웹툰/.", undefined]) {
      expect(isProtectedComicCategory("/comics", category)).toBe(true);
    }
    for (const category of ["1_웹툰/작품", "임시", "_x", "1_", "a1_웹툰", "1웹툰"]) {
      expect(isProtectedComicCategory("/comics", category)).toBe(false);
    }
  });

  it("만화가 아니면 막지 않는다", () => {
    expect(isProtectedComicCategory("", "1_fiction")).toBe(false);
  });
});
