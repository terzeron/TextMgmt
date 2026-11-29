// @vitest-environment jsdom
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { render, screen, cleanup, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";

const outletContext = { role: undefined };

vi.mock("react-router-dom", async () => {
  const actual = await vi.importActual("react-router-dom");
  return {
    ...actual,
    useOutletContext: () => outletContext,
  };
});

// 최근 조회 응답을 테스트가 정한다. null이면 콜백을 부르지 않는다.
const latestResponse = { data: null, error: null };
const rawJsonGetReq = vi.fn((url, resolve, reject) => {
  if (latestResponse.error) reject(latestResponse.error);
  else if (latestResponse.data) resolve(latestResponse.data);
});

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
    latestResponse.data = null;
    latestResponse.error = null;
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

  describe("최근 조회", () => {
    const renderHome = () =>
      render(
        <MemoryRouter>
          <Home />
        </MemoryRouter>,
      );

    it("role 이 없으면 최근 조회를 요청하지 않는다", () => {
      renderHome();
      expect(rawJsonGetReq).not.toHaveBeenCalled();
      expect(screen.queryByTestId("recent-view")).toBeNull();
    });

    it("최근 책을 h2 아래 표지로 보여 주고 책 보기로 연결한다", async () => {
      outletContext.role = "viewer";
      latestResponse.data = {
        status: "success",
        result: {
          content_type: "book",
          book: { book_id: 7, title: "책 제목", category: "소설/한국", file_type: "epub", file_path: "소설/한국/a.epub" },
        },
      };
      renderHome();

      expect(rawJsonGetReq.mock.calls[0][0]).toBe("/view-history/latest");
      const heading = await screen.findByRole("heading", { level: 2, name: "최근 조회" });
      const link = screen.getByRole("link", { name: "책 제목" });
      expect(link.getAttribute("href")).toBe("/book-view/7?category=%EC%86%8C%EC%84%A4%2F%ED%95%9C%EA%B5%AD");
      expect(heading.compareDocumentPosition(link) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      expect(link.querySelector(".cover-grid-cover")).not.toBeNull();
    });

    it("최근 만화는 만화 보기로 연결하고 카테고리가 없으면 _root 를 쓴다", async () => {
      outletContext.role = "admin";
      latestResponse.data = {
        status: "success",
        result: { content_type: "comic", book: { book_id: 3, title: "만화", file_type: "zip" } },
      };
      renderHome();

      const link = await screen.findByRole("link", { name: "만화" });
      expect(link.getAttribute("href")).toBe("/comics-view/3?category=_root");
      // 서버가 표지를 만들 수 없는 포맷은 포맷명 박스로 그린다
      expect(link.textContent).toBe("ZIP");
    });

    it("이력이 없으면 아무것도 그리지 않는다", async () => {
      outletContext.role = "viewer";
      latestResponse.data = { status: "success", result: null };
      renderHome();

      await waitFor(() => expect(rawJsonGetReq).toHaveBeenCalled());
      expect(screen.queryByTestId("recent-view")).toBeNull();
    });

    it("요청이 실패하거나 실패 응답이면 아무것도 그리지 않는다", async () => {
      outletContext.role = "viewer";
      latestResponse.error = new Error("503");
      renderHome();
      await waitFor(() => expect(rawJsonGetReq).toHaveBeenCalled());
      expect(screen.queryByTestId("recent-view")).toBeNull();
      cleanup();

      latestResponse.error = null;
      latestResponse.data = { status: "failure", result: { content_type: "book", book: { book_id: 1 } } };
      renderHome();
      expect(screen.queryByTestId("recent-view")).toBeNull();
    });
  });
});
