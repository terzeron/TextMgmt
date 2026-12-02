export const PROTECTED_COMIC_CATEGORY_TITLE = "최상위·번호_장르 카테고리는 삭제할 수 없습니다";

// 만화 루트와 루트 바로 아래 `숫자_이름` 카테고리(1_웹툰 등)는 서버가 삭제를 거부한다. 판정 규칙은 서버와 같다.
export function isProtectedComicCategory(apiPrefix, category) {
  if (apiPrefix !== "/comics") return false;
  const parts = String(category ?? "").split("/").filter((part) => part && part !== ".");
  return parts.length === 0 || (parts.length === 1 && /^\d+_.+$/.test(parts[0]));
}
