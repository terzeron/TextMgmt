// @vitest-environment jsdom
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, screen, cleanup, waitFor, within } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";

const outletContext = { role: undefined };

vi.mock("react-router-dom", async () => {
  const actual = await vi.importActual("react-router-dom");
  return {
    ...actual,
    useOutletContext: () => outletContext,
  };
});

// URL별 응답을 테스트가 정한다. Error면 실패 콜백, 없으면 콜백을 부르지 않는다.
const responses = {};
const rawJsonGetReq = vi.fn((url, resolve, reject) => {
  const response = responses[url];
  if (response instanceof Error) reject(response);
  else if (response) resolve(response);
});
const RECENT_URL = "/view-history/latest";
const LATEST_BOOK_URL = "/latest?limit=1";
const LATEST_COMIC_URL = "/comics/latest?limit=1";

vi.mock("../src/Common.js", async () => {
  const actual = await vi.importActual("../src/Common.js");
  return { ...actual, rawJsonGetReq: (...args) => rawJsonGetReq(...args) };
});

import Home from "../src/Home";

describe("Home", () => {
  beforeEach(() => {
    vi.stubGlobal(
      "fetch",
      vi.fn(() => Promise.resolve({ ok: true })),
    );
  });

  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
    outletContext.role = undefined;
    for (const url of Object.keys(responses)) delete responses[url];
    rawJsonGetReq.mockClear();
  });

  it("role 이 없으면 /wake 를 호출하지 않는다", () => {
    outletContext.role = undefined;
    render(<Home />);
    expect(screen.getByText("우진은채네 책방")).toBeDefined();
    expect(fetch).not.toHaveBeenCalled();
  });

  it("role 이 있으면 /wake 를 호출한다", () => {
    outletContext.role = "admin";
    render(<Home />);
    expect(fetch).toHaveBeenCalledWith("/wake");
  });

  it("/wake 호출이 실패해도 렌더링을 막지 않는다", () => {
    outletContext.role = "user";
    fetch.mockReturnValueOnce(Promise.reject(new Error("offline")));
    render(<Home />);
    expect(screen.getByText("우진은채네 책방")).toBeDefined();
  });

  it("빌드 ID를 화면 하단에 고정해 표시한다", () => {
    render(<Home />);
    const footer = screen.getByTestId("build-id");
    // vite define이 타임스탬프나 이미지 태그를 박으므로 값 형식은 검증하지 않는다
    expect(footer.textContent).toMatch(/^build: .+$/);
    expect(footer.style.position).toBe("fixed");
    expect(footer.style.bottom).toBe("0px");
    expect(footer.style.left).toBe("0px");
    expect(footer.style.right).toBe("0px");
  });

  it("__APP_BUILD_ID__ 정의가 없으면 dev로 표시한다", async () => {
    const saved = globalThis.__APP_BUILD_ID__;
    delete globalThis.__APP_BUILD_ID__;
    vi.resetModules();
    try {
      const { default: FreshHome } = await import("../src/Home");
      render(<FreshHome />);
      expect(screen.getByTestId("build-id").textContent).toBe("build: dev");
    } finally {
      if (saved !== undefined) globalThis.__APP_BUILD_ID__ = saved;
    }
  });

  describe("표지 섹션", () => {
    const renderHome = () =>
      render(
        <MemoryRouter>
          <Home />
        </MemoryRouter>,
      );
    const novel = { book_id: 7, title: "책 제목", category: "소설/한국", file_type: "epub", file_path: "소설/한국/a.epub" };
    const comic = { book_id: 3, title: "만화 제목", file_type: "zip" };

    it("role 이 없으면 아무것도 요청하지 않는다", () => {
      renderHome();
      expect(rawJsonGetReq).not.toHaveBeenCalled();
      expect(screen.queryByTestId("recent-view")).toBeNull();
      expect(screen.queryByTestId("latest-registered")).toBeNull();
    });

    it("최근 조회는 책과 만화를 h2 아래에 하나씩 보여 주고 각 보기로 연결한다", async () => {
      outletContext.role = "viewer";
      responses[RECENT_URL] = { status: "success", result: { book: novel, comic } };
      renderHome();

      const heading = await screen.findByRole("heading", { level: 2, name: "최근 조회" });
      const section = screen.getByTestId("recent-view");
      const bookLink = within(screen.getByTestId("recent-view-book")).getByRole("link", { name: "책 제목" });
      const comicLink = within(screen.getByTestId("recent-view-comic")).getByRole("link", { name: "만화 제목" });
      expect(bookLink.getAttribute("href")).toBe("/book-view/7?category=%EC%86%8C%EC%84%A4%2F%ED%95%9C%EA%B5%AD");
      // 카테고리가 없으면 _root 를 쓴다
      expect(comicLink.getAttribute("href")).toBe("/comics-view/3?category=_root");
      expect(within(screen.getByTestId("recent-view-book")).getByText("책")).toBeDefined();
      expect(within(screen.getByTestId("recent-view-comic")).getByText("만화")).toBeDefined();
      expect(heading.compareDocumentPosition(bookLink) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      expect(section.className).not.toContain("text-center");
      expect(bookLink.querySelector(".cover-grid-cover")).not.toBeNull();
      // 서버가 표지를 만들 수 없는 포맷은 포맷명 박스로 그린다
      expect(comicLink.querySelector(".cover-grid-placeholder").textContent).toBe("ZIP");
      // 표지 아래에 작품명을 적는다
      expect(bookLink.querySelector(".cover-grid-cover + .cover-grid-title").textContent).toBe("책 제목");
      expect(comicLink.querySelector(".cover-grid-title").textContent).toBe("만화 제목");
    });

    it("한 유형만 있으면 그 유형만 보여 준다", async () => {
      outletContext.role = "viewer";
      responses[RECENT_URL] = { status: "success", result: { book: null, comic: { book_id: 5, title: "포맷 모름" } } };
      renderHome();

      const shown = await screen.findByTestId("recent-view-comic");
      expect(screen.queryByTestId("recent-view-book")).toBeNull();
      // file_type 이 없으면 표지 요청 없이 "?" 상자를 그린다
      expect(shown.querySelector(".cover-grid-placeholder").textContent).toBe("?");
    });

    it("최신 등록은 최근 조회 아래에 책 1권과 만화 1권을 보여 준다", async () => {
      outletContext.role = "admin";
      responses[RECENT_URL] = { status: "success", result: { book: novel, comic: null } };
      responses[LATEST_BOOK_URL] = { status: "success", result: [{ book_id: 11, title: "새 책", category: "IT", file_type: "pdf" }] };
      responses[LATEST_COMIC_URL] = { status: "success", result: [{ book_id: 21, title: "새 만화 1권", display_title: "01 [작가] 작품", category: "웹툰/작품", file_type: "epub" }] };
      renderHome();

      const latest = await screen.findByTestId("latest-registered");
      expect(within(latest).getByRole("heading", { level: 2, name: "최신 등록" })).toBeDefined();
      expect(within(latest).getByRole("link", { name: "새 책" }).getAttribute("href")).toBe("/book-view/11?category=IT");
      // 만화는 작품 디렉터리 이름(display_title)을 쓰고 "번호 [작가]" 접두어를 뗀다
      expect(within(latest).getByTestId("latest-registered-comic").querySelector(".cover-grid-title").textContent).toBe("작품");
      expect(within(latest).getByRole("link", { name: "새 만화 1권" }).getAttribute("href")).toBe("/comics-view/21?category=%EC%9B%B9%ED%88%B0%2F%EC%9E%91%ED%92%88");
      const recent = screen.getByTestId("recent-view");
      expect(recent.compareDocumentPosition(latest) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    });

    it("이력과 최신 목록이 비어 있으면 섹션을 그리지 않는다", async () => {
      outletContext.role = "viewer";
      responses[RECENT_URL] = { status: "success", result: { book: null, comic: null } };
      responses[LATEST_BOOK_URL] = { status: "success", result: [] };
      responses[LATEST_COMIC_URL] = { status: "success", result: [] };
      renderHome();

      await waitFor(() => expect(rawJsonGetReq).toHaveBeenCalledTimes(3));
      expect(screen.queryByTestId("recent-view")).toBeNull();
      expect(screen.queryByTestId("latest-registered")).toBeNull();
    });

    it("요청이 실패하거나 실패 응답이면 섹션을 그리지 않는다", async () => {
      outletContext.role = "viewer";
      responses[RECENT_URL] = new Error("503");
      responses[LATEST_BOOK_URL] = new Error("503");
      responses[LATEST_COMIC_URL] = { status: "failure", result: [comic] };
      renderHome();
      await waitFor(() => expect(rawJsonGetReq).toHaveBeenCalledTimes(3));
      expect(screen.queryByTestId("recent-view")).toBeNull();
      expect(screen.queryByTestId("latest-registered")).toBeNull();
      cleanup();

      responses[RECENT_URL] = { status: "failure", result: { book: novel } };
      responses[LATEST_BOOK_URL] = { status: "success", result: null };
      renderHome();
      expect(screen.queryByTestId("recent-view")).toBeNull();
      expect(screen.queryByTestId("latest-registered")).toBeNull();
    });
  });
});
