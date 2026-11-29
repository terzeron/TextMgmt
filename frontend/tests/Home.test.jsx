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
const LATEST_BOOK_URL = "/latest?limit=2";
const LATEST_COMIC_URL = "/comics/latest?limit=2&covered=true";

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
    const workCover = { book_id: 30, title: "작품 1권", category: "1_웹툰/작품", file_type: "epub", file_path: "1_웹툰/작품/1권.epub" };
    const lastEpisode = {
      book_id: 33,
      title: "작품 4권",
      category: "1_웹툰/작품",
      file_type: "pdf",
      display_title: "작품",
      cover: workCover,
    };
    const cards = (section) => [...section.querySelectorAll(".cover-grid > a.cover-grid-card")];

    it("role 이 없으면 아무것도 요청하지 않는다", () => {
      renderHome();
      expect(rawJsonGetReq).not.toHaveBeenCalled();
      expect(screen.queryByTestId("recent-view")).toBeNull();
      expect(screen.queryByTestId("latest-registered")).toBeNull();
    });

    it("최근 조회는 최신 책 탭과 같은 커버 카드로 책과 만화를 하나씩 보여 준다", async () => {
      outletContext.role = "viewer";
      responses[RECENT_URL] = { status: "success", result: { book: novel, comic: lastEpisode } };
      renderHome();

      const section = await screen.findByTestId("recent-view");
      expect(within(section).getByRole("heading", { level: 2, name: "최근 조회" })).toBeDefined();
      const [bookCard, comicCard] = cards(section);
      expect(bookCard.getAttribute("href")).toBe("/book-view/7?category=%EC%86%8C%EC%84%A4%2F%ED%95%9C%EA%B5%AD");
      expect(bookCard.getAttribute("target")).toBe("_blank");
      expect(bookCard.querySelector(".cover-grid-title").textContent).toBe("책 제목");
      // 만화 링크는 마지막에 본 권(33)으로, 표지는 작품 대표 권(30)으로, 제목은 작품명으로 그린다
      expect(comicCard.getAttribute("href")).toBe("/comics-view/33?category=1_%EC%9B%B9%ED%88%B0%2F%EC%9E%91%ED%92%88");
      expect(comicCard.querySelector(".cover-grid-title").textContent).toBe("작품");
      await waitFor(() => expect(comicCard.querySelector("img").getAttribute("src")).toMatch(/\/comics\/cover\/30\?/));
      await waitFor(() => expect(bookCard.querySelector("img").getAttribute("src")).toMatch(/\/cover\/7\?/));
    });

    it("작품 표지가 없으면 마지막에 본 권의 표지를 쓰고, 한 유형만 있으면 그 유형만 보여 준다", async () => {
      outletContext.role = "viewer";
      responses[RECENT_URL] = { status: "success", result: { book: null, comic: { book_id: 5, title: "단편", file_type: "zip" } } };
      renderHome();

      const section = await screen.findByTestId("recent-view");
      const [card, ...rest] = cards(section);
      expect(rest).toHaveLength(0);
      expect(card.getAttribute("href")).toBe("/comics-view/5?category=_root");
      // 서버가 표지를 만들 수 없는 포맷은 포맷명 박스로 그린다
      expect(card.querySelector(".cover-grid-placeholder").textContent).toBe("ZIP");
    });

    it("최신 등록은 최근 조회 아래에 책 2권, 표지 있는 만화 2권을 차례로 보여 준다", async () => {
      outletContext.role = "admin";
      responses[RECENT_URL] = { status: "success", result: { book: novel, comic: null } };
      responses[LATEST_BOOK_URL] = {
        status: "success",
        result: [
          { book_id: 11, title: "새 책 1", category: "IT", file_type: "pdf" },
          { book_id: 12, title: "새 책 2", category: "IT", file_type: "pdf" },
          { book_id: 13, title: "넘치는 책", category: "IT", file_type: "pdf" },
        ],
      };
      responses[LATEST_COMIC_URL] = {
        status: "success",
        result: [
          { book_id: 21, title: "새 만화 1권", display_title: "01 [작가] 작품 가", category: "1_웹툰/작품 가", file_type: "epub" },
          { book_id: 22, title: "다른 만화 1권", display_title: "작품 나", category: "1_웹툰/작품 나", file_type: "epub" },
        ],
      };
      renderHome();

      const latest = await screen.findByTestId("latest-registered");
      await waitFor(() => expect(cards(latest)).toHaveLength(4));
      expect(within(latest).getByRole("heading", { level: 2, name: "최신 등록" })).toBeDefined();
      expect(cards(latest).map((card) => card.getAttribute("href"))).toEqual([
        "/book-view/11?category=IT",
        "/book-view/12?category=IT",
        "/comics-view/21?category=1_%EC%9B%B9%ED%88%B0%2F%EC%9E%91%ED%92%88%20%EA%B0%80",
        "/comics-view/22?category=1_%EC%9B%B9%ED%88%B0%2F%EC%9E%91%ED%92%88%20%EB%82%98",
      ]);
      // 만화는 작품 디렉터리 이름을 쓰고 "번호 [작가]" 접두어를 뗀다
      expect(cards(latest)[2].querySelector(".cover-grid-title").textContent).toBe("작품 가");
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
      responses[LATEST_COMIC_URL] = { status: "failure", result: [lastEpisode] };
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
