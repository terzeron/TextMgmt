// @vitest-environment jsdom
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import {
  render,
  screen,
  fireEvent,
  waitFor,
  cleanup,
} from "@testing-library/react";
import {
  MemoryRouter,
  Route,
  Routes,
  useNavigate,
  useOutletContext,
} from "react-router-dom";
/* eslint-disable react/prop-types -- 테스트 mock 컴포넌트는 throwaway라 PropTypes 검증 불필요 */
import Navigation from "../src/Navigation";
import * as Common from "../src/Common";

// Mock @react-oauth/google
vi.mock("@react-oauth/google", () => ({
  GoogleOAuthProvider: ({ children }) => (
    <div data-testid="google-oauth-provider">{children}</div>
  ),
  GoogleLogin: ({ onSuccess, onError, useOneTap, auto_select }) => (
    <div
      data-testid="google-login-wrapper"
      data-one-tap={String(Boolean(useOneTap))}
      data-auto-select={String(Boolean(auto_select))}
    >
      <button
        data-testid="google-login"
        onClick={() => onSuccess({ credential: "test-token" })}
      >
        Google Login Mock
      </button>
      <button
        data-testid="google-login-error"
        onClick={() => onError && onError()}
      >
        Google Login Error Mock
      </button>
    </div>
  ),
  googleLogout: vi.fn(),
}));

// Mock Common.js
vi.mock("../src/Common", async () => {
  const actual = await vi.importActual("../src/Common");
  return {
    ...actual,
    rawJsonGetReq: vi.fn(),
    getApiUrlPrefix: vi.fn(() => "/api"),
    tryRefreshToken: vi.fn(),
    refreshOnVisible: vi.fn(() => Promise.resolve(true)),
    startProactiveRefresh: vi.fn(),
    stopProactiveRefresh: vi.fn(),
    handleSessionExpired: vi.fn(),
  };
});

vi.mock("../src/clientLogger.js", () => ({ reportClientError: vi.fn() }));
import { reportClientError } from "../src/clientLogger.js";

// Mock window.matchMedia
if (!window.matchMedia) {
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    value: vi.fn().mockImplementation((query) => ({
      matches: false,
      media: query,
      onchange: null,
      addListener: vi.fn(),
      removeListener: vi.fn(),
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      dispatchEvent: vi.fn(),
    })),
  });
}

describe("Navigation Component", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    window.sessionStorage.clear();
    window.__ENV__ = {
      VITE_API_URL_PREFIX: "/api",
      VITE_GOOGLE_CLIENT_ID: "test-client-id",
    };
    vi.stubGlobal("fetch", vi.fn());
    vi.stubGlobal("alert", vi.fn());
  });

  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
  });

  it("loads session on mount", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      status: 200,
      json: async () => ({
        status: "success",
        result: { role: "admin", name: "Test User", email: "test@example.com" },
      }),
    });

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    await waitFor(() => {
      expect(screen.getByText("책 편집")).toBeDefined();
    });
    expect(screen.getByText("최신 책")).toBeDefined();
    expect(screen.getByText("최신 만화")).toBeDefined();
    expect(fetch).toHaveBeenCalledWith("/api/auth/me", expect.anything());
  });

  it("최상위 탭을 구분자 문자 없이 현대적인 탭 class로 렌더링한다", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      status: 200,
      json: async () => ({
        status: "success",
        result: { role: "admin", name: "Test User", email: "test@example.com" },
      }),
    });

    const { container } = render(
      <MemoryRouter initialEntries={["/book-view"]}>
        <Navigation />
      </MemoryRouter>,
    );

    await screen.findByText("관리");

    const topTabs = container.querySelector(".textmgmt-top-tabs");
    expect(topTabs).toBeTruthy();
    expect(topTabs.textContent).not.toContain("|");

    const tabLinks = Array.from(
      topTabs.querySelectorAll(".textmgmt-top-tab"),
    );
    expect(tabLinks.map((link) => link.textContent)).toEqual([
      "책",
      "최신 책",
      "만화",
      "최신 만화",
      "책 편집",
      "만화 편집",
      "관리",
    ]);
    expect(
      screen.getByRole("link", { name: "책" }).classList.contains("active"),
    ).toBe(true);
  });

  it("handles login success", async () => {
    // Initial session check fails
    fetch.mockResolvedValueOnce({ ok: false });

    // Google auth verification success
    fetch.mockResolvedValueOnce({
      ok: true,
      status: 200,
      json: async () => ({
        role: "viewer",
        name: "Viewer User",
        email: "viewer@example.com",
      }),
    });

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    const loginButton = await screen.findByTestId("google-login");
    fireEvent.click(loginButton);

    await waitFor(() => {
      expect(screen.queryByText("책 편집")).toBeNull();
      expect(screen.getByText("책")).toBeDefined();
    });
  });

  it("handles logout", async () => {
    // Initial session check success
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ status: "success", result: { role: "admin" } }),
    });
    // Logout API success
    fetch.mockResolvedValueOnce({ ok: true });

    const { container } = render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    // Wait for admin menu to appear
    await screen.findByText("관리");

    // Find user dropdown toggle. It might not have a button role because it's a div
    const userDropdown = container.querySelector(".dropdown-toggle");
    fireEvent.click(userDropdown);

    const logoutButton = screen.getByText("로그아웃");
    fireEvent.click(logoutButton);

    await waitFor(() => {
      expect(fetch).toHaveBeenCalledWith("/api/auth/logout", expect.anything());
      expect(screen.getByTestId("google-login")).toBeDefined();
    });
  });

  it("드롭다운의 기록을 누르면 /history 로 이동한다", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ status: "success", result: { role: "admin" } }),
    });

    const { container } = render(
      <MemoryRouter initialEntries={["/book-view"]}>
        <Routes>
          <Route element={<Navigation />}>
            <Route path="/book-view" element={<div>Book Page</div>} />
            <Route path="/history" element={<div>History Page</div>} />
          </Route>
        </Routes>
      </MemoryRouter>,
    );

    await screen.findByText("관리");
    fireEvent.click(container.querySelector(".dropdown-toggle"));
    fireEvent.click(screen.getByText("기록"));

    expect(await screen.findByText("History Page")).toBeDefined();
  });

  it("viewer 가 /history 로 들어와도 홈으로 돌려보내지 않는다", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({
        status: "success",
        result: { role: "viewer", name: "V" },
      }),
    });

    Common.rawJsonGetReq.mockImplementation((url, resolve) => {
      if (url.includes("hidden-categories")) {
        resolve({ status: "success", result: [] });
      }
    });

    render(
      <MemoryRouter initialEntries={["/history"]}>
        <Routes>
          <Route path="/history" element={<Navigation />}>
            <Route index element={<div>History Outlet</div>} />
          </Route>
          <Route path="/" element={<div>Home Redirect</div>} />
        </Routes>
      </MemoryRouter>,
    );

    // 숨김 카테고리 조회는 viewer 역할이 정해진 뒤에 일어난다.
    await waitFor(() => {
      expect(Common.rawJsonGetReq.mock.calls.some(([url]) => url.includes("hidden-categories"))).toBe(true);
    });
    expect(screen.getByText("History Outlet")).toBeDefined();
    expect(screen.queryByText("Home Redirect")).toBeNull();
  });

  it("performs search when keyword is entered and button clicked", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ status: "success", result: { role: "admin" } }),
    });

    Common.rawJsonGetReq.mockImplementation((url, resolve) => {
      if (url.includes("search")) {
        resolve({
          status: "success",
          result: [{ id: 1, title: "Found Book" }],
          total: 1,
        });
      }
    });

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    const input = await screen.findByPlaceholderText(/키워드/i);
    fireEvent.change(input, { target: { value: "python" } });

    const searchButton = screen.getByRole("button", { name: /검색/i });
    fireEvent.click(searchButton);

    await waitFor(() => {
      expect(Common.rawJsonGetReq).toHaveBeenCalledWith(
        expect.stringContaining("search/python"),
        expect.any(Function),
        expect.any(Function),
      );
    });
  });

  it("전체 카테고리로 재검색하고 더 보기에도 카테고리를 유지한다", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ status: "success", result: { role: "admin" } }),
    });

    const page = Array.from({ length: 10 }, (_, index) => ({
      book_id: index + 1,
      title: `책 ${index + 1}`,
      category: "과학",
    }));
    Common.rawJsonGetReq.mockImplementation((url, resolve) => {
      if (url === "/categories") {
        resolve({
          status: "success",
          result: {
            _root: 1,
            과학: 20,
            "과학/천문": 5,
            소설: 30,
            "소설/판타지": 4,
          },
        });
      }
      if (url.includes("/search/")) {
        resolve({ status: "success", result: page, total: 20 });
      }
    });

    function SearchHarness() {
      const context = useOutletContext();
      return (
        <>
          <select
            aria-label="테스트 카테고리"
            value={context.selectedSearchCategory}
            onChange={(event) =>
              context.handleSearchCategoryChange(event.target.value)
            }
          >
            <option value="">전체 카테고리</option>
            {context.searchCategories.map((category) => (
              <option key={category} value={category}>
                {category}
              </option>
            ))}
          </select>
          <button type="button" onClick={context.handleLoadMore}>
            더 보기
          </button>
        </>
      );
    }

    render(
      <MemoryRouter initialEntries={["/book-view"]}>
        <Routes>
          <Route element={<Navigation />}>
            <Route path="/book-view" element={<SearchHarness />} />
          </Route>
        </Routes>
      </MemoryRouter>,
    );

    const input = await screen.findByPlaceholderText(/키워드/i);
    fireEvent.change(input, { target: { value: "우주" } });
    fireEvent.click(screen.getByRole("button", { name: /검색/i }));

    const categorySelect = await screen.findByRole("combobox", {
      name: "테스트 카테고리",
    });
    expect(screen.getByRole("option", { name: "소설" })).toBeTruthy();
    expect(screen.queryByRole("option", { name: "과학/천문" })).toBeNull();
    expect(screen.queryByRole("option", { name: "소설/판타지" })).toBeNull();
    fireEvent.change(categorySelect, { target: { value: "과학" } });

    await waitFor(() => {
      const categoryCall = Common.rawJsonGetReq.mock.calls.find(
        ([url]) =>
          url.includes("/search/") &&
          url.includes("category=%EA%B3%BC%ED%95%99") &&
          url.includes("offset=0") &&
          url.includes("limit=10"),
      );
      expect(categoryCall).toBeTruthy();
    });

    fireEvent.click(screen.getByRole("button", { name: "더 보기" }));

    await waitFor(() => {
      const loadMoreCall = Common.rawJsonGetReq.mock.calls.find(
        ([url]) =>
          url.includes("/search/") &&
          url.includes("category=%EA%B3%BC%ED%95%99") &&
          url.includes("offset=10") &&
          url.includes("limit=10"),
      );
      expect(loadMoreCall).toBeTruthy();
    });
  });

  it("loads hidden categories for viewer", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ status: "success", result: { role: "viewer" } }),
    });

    Common.rawJsonGetReq.mockImplementation((url, resolve) => {
      if (url.includes("hidden-categories")) {
        resolve({ status: "success", result: ["cat1", "cat2"] });
      }
    });

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    await waitFor(() => {
      expect(Common.rawJsonGetReq).toHaveBeenCalledWith(
        expect.stringContaining("hidden-categories"),
        expect.any(Function),
        expect.any(Function),
      );
    });
  });

  it("calls error callback when hidden-categories fetch fails", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({
        status: "success",
        result: { role: "viewer", name: "V" },
      }),
    });

    Common.rawJsonGetReq.mockImplementation((url, _resolve, reject) => {
      if (url.includes("hidden-categories")) {
        reject(new Error("network error"));
      }
    });

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    await waitFor(() => {
      expect(Common.rawJsonGetReq).toHaveBeenCalledWith(
        expect.stringContaining("hidden-categories"),
        expect.any(Function),
        expect.any(Function),
      );
    });
  });

  it("appends exclude_categories when viewer has hidden categories and searches", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({
        status: "success",
        result: { role: "viewer", name: "V" },
      }),
    });

    Common.rawJsonGetReq.mockImplementation((url, resolve) => {
      if (url.includes("hidden-categories")) {
        resolve({ status: "success", result: ["cat1", "cat2"] });
      }
      if (url.includes("search")) {
        resolve({ status: "success", result: [], total: 0 });
      }
    });

    render(
      <MemoryRouter initialEntries={["/book-view"]}>
        <Routes>
          <Route path="/book-view" element={<Navigation />} />
        </Routes>
      </MemoryRouter>,
    );

    const input = await screen.findByPlaceholderText(/키워드/i);
    fireEvent.change(input, { target: { value: "test" } });
    fireEvent.click(screen.getByRole("button", { name: /검색/i }));

    await waitFor(() => {
      const searchCall = Common.rawJsonGetReq.mock.calls.find((c) =>
        c[0].includes("search"),
      );
      expect(searchCall[0]).toContain("exclude_categories=");
      expect(searchCall[0]).toContain("cat1");
    });
  });

  it("handles search returning non-success status", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ status: "success", result: { role: "admin" } }),
    });

    Common.rawJsonGetReq.mockImplementation((url, resolve) => {
      if (url.includes("search")) {
        resolve({ status: "error" });
      }
    });

    render(
      <MemoryRouter initialEntries={["/book-view"]}>
        <Routes>
          <Route path="/book-view" element={<Navigation />} />
        </Routes>
      </MemoryRouter>,
    );

    const input = await screen.findByPlaceholderText(/키워드/i);
    fireEvent.change(input, { target: { value: "test" } });
    fireEvent.click(screen.getByRole("button", { name: /검색/i }));

    await waitFor(() => {
      expect(Common.rawJsonGetReq).toHaveBeenCalledWith(
        expect.stringContaining("search/test"),
        expect.any(Function),
        expect.any(Function),
      );
    });
  });

  it("handles search error callback", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ status: "success", result: { role: "admin" } }),
    });

    Common.rawJsonGetReq.mockImplementation((url, _resolve, reject) => {
      if (url.includes("search")) {
        reject(new Error("search failed"));
      }
    });

    render(
      <MemoryRouter initialEntries={["/book-view"]}>
        <Routes>
          <Route path="/book-view" element={<Navigation />} />
        </Routes>
      </MemoryRouter>,
    );

    const input = await screen.findByPlaceholderText(/키워드/i);
    fireEvent.change(input, { target: { value: "test" } });
    fireEvent.click(screen.getByRole("button", { name: /검색/i }));

    await waitFor(() => {
      expect(Common.rawJsonGetReq).toHaveBeenCalledWith(
        expect.stringContaining("search/test"),
        expect.any(Function),
        expect.any(Function),
      );
    });
  });

  it("handles form submit event for search", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ status: "success", result: { role: "admin" } }),
    });

    Common.rawJsonGetReq.mockImplementation((url, resolve) => {
      if (url.includes("search")) {
        resolve({ status: "success", result: [], total: 0 });
      }
    });

    render(
      <MemoryRouter initialEntries={["/book-view"]}>
        <Routes>
          <Route path="/book-view" element={<Navigation />} />
        </Routes>
      </MemoryRouter>,
    );

    const input = await screen.findByPlaceholderText(/키워드/i);
    fireEvent.change(input, { target: { value: "formtest" } });
    fireEvent.submit(input.closest("form"));

    await waitFor(() => {
      expect(Common.rawJsonGetReq).toHaveBeenCalledWith(
        expect.stringContaining("search/formtest"),
        expect.any(Function),
        expect.any(Function),
      );
    });
  });

  it("logs error and returns early when clientId is missing", async () => {
    window.__ENV__ = {};

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    // Should not call /auth/me when clientId is missing
    expect(fetch).not.toHaveBeenCalled();
  });

  it("alerts on Google login API error (non-ok response)", async () => {
    fetch.mockResolvedValueOnce({ ok: false }); // session check
    fetch.mockResolvedValueOnce({ ok: false, status: 500 }); // google auth fails

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    const loginButton = await screen.findByTestId("google-login");
    fireEvent.click(loginButton);

    await waitFor(() => {
      expect(alert).toHaveBeenCalledWith(
        "Google 로그인 처리 중 오류가 발생했습니다.",
      );
    });
  });

  it("alerts on Google login onError callback", async () => {
    fetch.mockResolvedValueOnce({ ok: false }); // session check

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    const errorButton = await screen.findByTestId("google-login-error");
    fireEvent.click(errorButton);

    await waitFor(() => {
      expect(alert).toHaveBeenCalledWith("Google 로그인 실패");
    });
  });

  it("redirects viewer on non-allowed path", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({
        status: "success",
        result: { role: "viewer", name: "V" },
      }),
    });

    Common.rawJsonGetReq.mockImplementation((url, resolve) => {
      if (url.includes("hidden-categories")) {
        resolve({ status: "success", result: [] });
      }
    });

    render(
      <MemoryRouter initialEntries={["/admin"]}>
        <Routes>
          <Route path="/admin" element={<Navigation />} />
          <Route path="/" element={<div>Home Redirect</div>} />
        </Routes>
      </MemoryRouter>,
    );

    await waitFor(() => {
      expect(screen.getByText("Home Redirect")).toBeDefined();
    });
  });

  it("does not set login when Google auth returns no role", async () => {
    fetch.mockResolvedValueOnce({ ok: false }); // session check fails
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ name: "NoRole User", email: "norole@example.com" }),
    });

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    const loginButton = await screen.findByTestId("google-login");
    fireEvent.click(loginButton);

    // role is missing so login state won't be set, login button stays visible
    await waitFor(() => {
      expect(screen.getByTestId("google-login")).toBeDefined();
    });
  });

  it("handles handleLoadMore success callback", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ status: "success", result: { role: "admin" } }),
    });

    let loadMoreFn;
    Common.rawJsonGetReq.mockImplementation((url, resolve) => {
      if (url.includes("search")) {
        resolve({
          status: "success",
          result: [{ id: 1, title: "Book 1" }],
          total: 20,
        });
      }
    });

    // Use Outlet context consumer to get handleLoadMore
    const LoadMoreConsumer = () => {
      const { useOutletContext } = require("react-router-dom");
      const ctx = useOutletContext();
      loadMoreFn = ctx.handleLoadMore;
      return <div>Outlet Content</div>;
    };

    render(
      <MemoryRouter initialEntries={["/book-view"]}>
        <Routes>
          <Route path="/book-view" element={<Navigation />}>
            <Route index element={<LoadMoreConsumer />} />
          </Route>
        </Routes>
      </MemoryRouter>,
    );

    // Trigger a search first to set searchKeyword
    const input = await screen.findByPlaceholderText(/키워드/i);
    fireEvent.change(input, { target: { value: "loadtest" } });
    fireEvent.click(screen.getByRole("button", { name: /검색/i }));

    await waitFor(() => {
      expect(Common.rawJsonGetReq).toHaveBeenCalledWith(
        expect.stringContaining("search/loadtest"),
        expect.any(Function),
        expect.any(Function),
      );
    });

    // Now mock for load more
    Common.rawJsonGetReq.mockImplementation((url, resolve) => {
      if (url.includes("search")) {
        resolve({
          status: "success",
          result: [{ id: 2, title: "Book 2" }],
          total: 20,
        });
      }
    });

    // Call handleLoadMore
    await waitFor(() => {
      expect(loadMoreFn).toBeDefined();
    });
    loadMoreFn();

    await waitFor(() => {
      // Should have been called with offset=1 (one existing result)
      const calls = Common.rawJsonGetReq.mock.calls.filter((c) =>
        c[0].includes("search"),
      );
      expect(calls.length).toBeGreaterThanOrEqual(2);
    });
  });

  it("handles handleLoadMore error callback", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ status: "success", result: { role: "admin" } }),
    });

    let loadMoreFn;
    Common.rawJsonGetReq.mockImplementation((url, resolve) => {
      if (url.includes("search")) {
        resolve({
          status: "success",
          result: [{ id: 1, title: "Book 1" }],
          total: 20,
        });
      }
    });

    const LoadMoreConsumer = () => {
      const { useOutletContext } = require("react-router-dom");
      const ctx = useOutletContext();
      loadMoreFn = ctx.handleLoadMore;
      return <div>Outlet Content</div>;
    };

    render(
      <MemoryRouter initialEntries={["/book-view"]}>
        <Routes>
          <Route path="/book-view" element={<Navigation />}>
            <Route index element={<LoadMoreConsumer />} />
          </Route>
        </Routes>
      </MemoryRouter>,
    );

    const input = await screen.findByPlaceholderText(/키워드/i);
    fireEvent.change(input, { target: { value: "errtest" } });
    fireEvent.click(screen.getByRole("button", { name: /검색/i }));

    await waitFor(() => {
      expect(Common.rawJsonGetReq).toHaveBeenCalledWith(
        expect.stringContaining("search/errtest"),
        expect.any(Function),
        expect.any(Function),
      );
    });

    // Now mock for load more to fail
    Common.rawJsonGetReq.mockImplementation((url, _resolve, reject) => {
      if (url.includes("search")) {
        reject(new Error("load more failed"));
      }
    });

    await waitFor(() => {
      expect(loadMoreFn).toBeDefined();
    });
    loadMoreFn();

    await waitFor(() => {
      const calls = Common.rawJsonGetReq.mock.calls.filter((c) =>
        c[0].includes("search"),
      );
      expect(calls.length).toBeGreaterThanOrEqual(2);
    });
  });

  it("navigates to book-view when searching from home", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ status: "success", result: { role: "admin" } }),
    });

    Common.rawJsonGetReq.mockImplementation((url, resolve) => {
      if (url.includes("search")) {
        resolve({ status: "success", result: [] });
      }
    });

    render(
      <MemoryRouter initialEntries={["/"]}>
        <Routes>
          <Route path="/" element={<Navigation />} />
          <Route path="/book-view" element={<div>Book View Page</div>} />
        </Routes>
      </MemoryRouter>,
    );

    const input = await screen.findByPlaceholderText(/키워드/i);
    fireEvent.change(input, { target: { value: "test" } });
    fireEvent.click(screen.getByRole("button", { name: /검색/i }));

    await waitFor(() => {
      expect(screen.getByText("Book View Page")).toBeDefined();
    });
  });

  it("refreshes token and retries /auth/me on 401", async () => {
    // 1st /auth/me → 401 (access token expired)
    fetch.mockResolvedValueOnce({ ok: false, status: 401 });
    // tryRefreshToken succeeds
    Common.tryRefreshToken.mockResolvedValueOnce(true);
    // 2nd /auth/me → success (after refresh)
    fetch.mockResolvedValueOnce({
      ok: true,
      status: 200,
      json: async () => ({
        status: "success",
        result: {
          role: "admin",
          name: "Refreshed User",
          email: "refreshed@example.com",
        },
      }),
    });

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    await waitFor(() => {
      expect(screen.getByText("책 편집")).toBeDefined();
    });
    expect(Common.tryRefreshToken).toHaveBeenCalledTimes(1);
    expect(fetch).toHaveBeenCalledTimes(2);
  });

  it("stays logged out when refresh fails on 401", async () => {
    // /auth/me → 401
    fetch.mockResolvedValueOnce({ ok: false, status: 401 });
    // tryRefreshToken fails
    Common.tryRefreshToken.mockResolvedValueOnce(false);

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    await waitFor(() => {
      expect(screen.getByTestId("google-login")).toBeDefined();
    });
    expect(Common.tryRefreshToken).toHaveBeenCalledTimes(1);
    // Should NOT retry /auth/me after failed refresh
    expect(fetch).toHaveBeenCalledTimes(1);
  });

  it("stays logged out when refresh succeeds but retry /auth/me fails", async () => {
    // 1st /auth/me → 401
    fetch.mockResolvedValueOnce({ ok: false, status: 401 });
    // tryRefreshToken succeeds
    Common.tryRefreshToken.mockResolvedValueOnce(true);
    // 2nd /auth/me → still fails (e.g., server error)
    fetch.mockResolvedValueOnce({ ok: false, status: 500 });

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    await waitFor(() => {
      expect(screen.getByTestId("google-login")).toBeDefined();
    });
    expect(fetch).toHaveBeenCalledTimes(2);
  });

  it("starts proactive refresh after successful session load", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      status: 200,
      json: async () => ({
        status: "success",
        result: {
          role: "admin",
          name: "Test",
          email: "test@example.com",
          expires_in: 3600,
        },
      }),
    });

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    await waitFor(() => {
      expect(screen.getByText("책 편집")).toBeDefined();
    });
    expect(Common.startProactiveRefresh).toHaveBeenCalledWith(3600);
  });

  it("starts proactive refresh with default when expires_in is absent", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      status: 200,
      json: async () => ({
        status: "success",
        result: {
          role: "admin",
          name: "Test",
          email: "test@example.com",
        },
      }),
    });

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    await waitFor(() => {
      expect(screen.getByText("책 편집")).toBeDefined();
    });
    // expires_in이 없으면 기본값 7200 사용
    expect(Common.startProactiveRefresh).toHaveBeenCalledWith(7200);
  });

  it("refreshes token on visibility change to visible", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      status: 200,
      json: async () => ({
        status: "success",
        result: {
          role: "admin",
          name: "Test",
          email: "test@example.com",
          expires_in: 7200,
        },
      }),
    });

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    await waitFor(() => {
      expect(screen.getByText("책 편집")).toBeDefined();
    });

    Common.refreshOnVisible.mockClear();

    // 탭이 다시 활성화되는 이벤트 시뮬레이션
    Object.defineProperty(document, "visibilityState", {
      value: "visible",
      writable: true,
    });
    document.dispatchEvent(new Event("visibilitychange"));

    // 여러 탭이 동시에 활성화될 때의 refresh 폭주를 막기 위해 디바운스된 진입점을 쓴다
    expect(Common.refreshOnVisible).toHaveBeenCalledTimes(1);
    expect(Common.tryRefreshToken).not.toHaveBeenCalled();
  });

  it("does not refresh token when tab becomes hidden", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      status: 200,
      json: async () => ({
        status: "success",
        result: {
          role: "admin",
          name: "Test",
          email: "test@example.com",
          expires_in: 7200,
        },
      }),
    });

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    await waitFor(() => {
      expect(screen.getByText("책 편집")).toBeDefined();
    });

    Common.tryRefreshToken.mockClear();
    Common.refreshOnVisible.mockClear();

    // 탭이 숨겨지는 이벤트 — refresh 호출 안 됨
    Object.defineProperty(document, "visibilityState", {
      value: "hidden",
      writable: true,
    });
    document.dispatchEvent(new Event("visibilitychange"));

    expect(Common.refreshOnVisible).not.toHaveBeenCalled();
    expect(Common.tryRefreshToken).not.toHaveBeenCalled();
  });

  it("cleans up visibility listener and timer on unmount", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      status: 200,
      json: async () => ({
        status: "success",
        result: {
          role: "admin",
          name: "Test",
          email: "test@example.com",
          expires_in: 7200,
        },
      }),
    });

    const { unmount } = render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    await waitFor(() => {
      expect(screen.getByText("책 편집")).toBeDefined();
    });

    Common.stopProactiveRefresh.mockClear();
    unmount();

    expect(Common.stopProactiveRefresh).toHaveBeenCalled();
  });

  it("renders GoogleLogin in a centered wrapper when logged out", async () => {
    fetch.mockResolvedValueOnce({ ok: false }); // session check fails → not logged in

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    const loginButton = await screen.findByTestId("google-login");
    // GoogleLogin mock root div → centering wrapper
    const wrapper = loginButton.parentElement.parentElement;
    expect(wrapper.style.display).toBe("flex");
    expect(wrapper.style.justifyContent).toBe("center");
    expect(wrapper.style.alignItems).toBe("center");
    // calc() 직렬화 형식은 jsdom 버전마다 달라 같은 값을 jsdom으로 정규화해 비교한다.
    const expected = document.createElement("div").style;
    expected.minHeight = "calc(100vh - 56px)";
    expect(wrapper.style.minHeight).toBe(expected.minHeight);
  });

  it("centering wrapper is absent after successful Google login", async () => {
    fetch.mockResolvedValueOnce({ ok: false }); // session check fails
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({
        role: "admin",
        name: "Admin User",
        email: "admin@example.com",
      }),
    }); // google auth succeeds

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    const loginButton = await screen.findByTestId("google-login");
    fireEvent.click(loginButton);

    await waitFor(() => {
      expect(screen.queryByTestId("google-login")).toBeNull();
    });
  });

  it("stops proactive refresh on logout", async () => {
    // 로그인 상태로 시작
    fetch.mockResolvedValueOnce({
      ok: true,
      status: 200,
      json: async () => ({
        status: "success",
        result: {
          role: "admin",
          name: "Test",
          email: "test@example.com",
          expires_in: 7200,
        },
      }),
    });

    const { container } = render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    await waitFor(() => {
      expect(screen.getByText("책 편집")).toBeDefined();
    });

    Common.stopProactiveRefresh.mockClear();

    // 드롭다운 열기 후 로그아웃 클릭
    fetch.mockResolvedValueOnce({ ok: true, status: 200 });
    const userDropdown = container.querySelector(".dropdown-toggle");
    fireEvent.click(userDropdown);
    const logoutBtn = screen.getByText("로그아웃");
    fireEvent.click(logoutBtn);

    await waitFor(() => {
      expect(Common.stopProactiveRefresh).toHaveBeenCalled();
    });
  });

  // Regression: session 확인이 늦어져도 빈 화면으로 보이지 않아야 한다.
  it("shows a loading state while session check is pending", async () => {
    let resolveSessionFetch;
    fetch.mockReturnValueOnce(
      new Promise((resolve) => {
        resolveSessionFetch = resolve;
      }),
    );
    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );
    // 관리자 화면을 먼저 노출하지 않고 진행 상태를 알린다.
    expect(screen.queryByTestId("google-login")).toBeNull();
    expect(screen.queryByText("책")).toBeNull();
    expect(screen.getByRole("status").textContent).toContain(
      "로그인 상태를 확인하는 중입니다.",
    );
    // Resolve with a failed session
    resolveSessionFetch({ ok: false, status: 401 });
    await waitFor(() => {
      expect(screen.getByTestId("google-login")).toBeDefined();
    });
  });

  it("shows login button after session check throws network error", async () => {
    fetch.mockRejectedValueOnce(new Error("network error"));
    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );
    // While fetch is in-flight, nothing should render
    expect(screen.queryByTestId("google-login")).toBeNull();
    await waitFor(() => {
      expect(screen.getByTestId("google-login")).toBeDefined();
    });
  });

  it("shows login button when clientId is missing without stalling", async () => {
    window.__ENV__ = {};
    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );
    await waitFor(() => {
      expect(screen.getByTestId("google-login")).toBeDefined();
    });
    expect(fetch).not.toHaveBeenCalled();
  });

  it("shows menu directly after session restore without flashing login screen", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      status: 200,
      json: async () => ({
        status: "success",
        result: {
          role: "admin",
          name: "Test User",
          email: "test@example.com",
          picture: "",
        },
      }),
    });
    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );
    // Login button must never appear — session should restore directly to menu
    expect(screen.queryByTestId("google-login")).toBeNull();
    await waitFor(() => {
      expect(screen.getByText("책 편집")).toBeDefined();
    });
    expect(screen.queryByTestId("google-login")).toBeNull();
  });

  // --- 추가 브랜치 커버리지 테스트 ---

  it("comics 컨텍스트에서 hidden-categories를 comic content_type으로 로드한다", async () => {
    // viewer로 세션 복원 (comics 경로)
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({
        status: "success",
        result: { role: "viewer", name: "V" },
      }),
    });

    Common.rawJsonGetReq.mockImplementation((url, resolve) => {
      if (url.includes("hidden-categories")) {
        resolve({ status: "success", result: [] });
      }
    });

    render(
      <MemoryRouter initialEntries={["/comics-view"]}>
        <Routes>
          <Route path="/comics-view" element={<Navigation />} />
        </Routes>
      </MemoryRouter>,
    );

    // isComicsContext === true → content_type=comic 브랜치 (line 55)
    await waitFor(() => {
      expect(Common.rawJsonGetReq).toHaveBeenCalledWith(
        expect.stringContaining("content_type=comic"),
        expect.any(Function),
        expect.any(Function),
      );
    });
  });

  it("comics 컨텍스트에서 검색 시 /comics search prefix를 사용한다", async () => {
    // admin이면 hidden-categories 호출 없음, comics prefix만 확인 (line 50)
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ status: "success", result: { role: "admin" } }),
    });

    Common.rawJsonGetReq.mockImplementation((url, resolve) => {
      if (url.includes("search")) {
        resolve({ status: "success", result: [], total: 0 });
      }
    });

    render(
      <MemoryRouter initialEntries={["/comics-view"]}>
        <Routes>
          <Route path="/comics-view" element={<Navigation />} />
        </Routes>
      </MemoryRouter>,
    );

    const input = await screen.findByPlaceholderText(/키워드/i);
    fireEvent.change(input, { target: { value: "comic" } });
    fireEvent.click(screen.getByRole("button", { name: /검색/i }));

    await waitFor(() => {
      const searchCall = Common.rawJsonGetReq.mock.calls.find((c) =>
        c[0].includes("search"),
      );
      // searchPrefix === "/comics" (line 50)
      expect(searchCall[0]).toContain("/comics/search/");
    });
  });

  it("hidden-categories 성공 응답에 result가 없으면 빈 배열로 설정한다", async () => {
    // line 61: setHiddenCategories(data.result || []) 의 || [] 브랜치
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({
        status: "success",
        result: { role: "viewer", name: "V" },
      }),
    });

    Common.rawJsonGetReq.mockImplementation((url, resolve) => {
      if (url.includes("hidden-categories")) {
        // status는 success지만 result 필드가 없음
        resolve({ status: "success" });
      }
      if (url.includes("search")) {
        resolve({ status: "success", result: [], total: 0 });
      }
    });

    render(
      <MemoryRouter initialEntries={["/book-view"]}>
        <Routes>
          <Route path="/book-view" element={<Navigation />} />
        </Routes>
      </MemoryRouter>,
    );

    const input = await screen.findByPlaceholderText(/키워드/i);
    fireEvent.change(input, { target: { value: "x" } });
    fireEvent.click(screen.getByRole("button", { name: /검색/i }));

    // hiddenCategories가 빈 배열이므로 exclude_categories가 붙지 않음
    await waitFor(() => {
      const searchCall = Common.rawJsonGetReq.mock.calls.find((c) =>
        c[0].includes("search"),
      );
      expect(searchCall[0]).not.toContain("exclude_categories");
    });
  });

  it("검색 성공 응답에 result/total이 없으면 기본값을 사용한다", async () => {
    // line 94-95: data.result || [], data.total || 0 의 폴백 브랜치
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ status: "success", result: { role: "admin" } }),
    });

    Common.rawJsonGetReq.mockImplementation((url, resolve) => {
      if (url.includes("search")) {
        // success지만 result/total 필드 누락
        resolve({ status: "success" });
      }
    });

    render(
      <MemoryRouter initialEntries={["/book-view"]}>
        <Routes>
          <Route path="/book-view" element={<Navigation />} />
        </Routes>
      </MemoryRouter>,
    );

    const input = await screen.findByPlaceholderText(/키워드/i);
    fireEvent.change(input, { target: { value: "nores" } });
    fireEvent.click(screen.getByRole("button", { name: /검색/i }));

    await waitFor(() => {
      expect(Common.rawJsonGetReq).toHaveBeenCalledWith(
        expect.stringContaining("search/nores"),
        expect.any(Function),
        expect.any(Function),
      );
    });
  });

  it("handleSearch는 키워드가 비어 있으면 검색을 실행하지 않는다", async () => {
    // line 83: if (searchKeyword) false 브랜치
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ status: "success", result: { role: "admin" } }),
    });

    Common.rawJsonGetReq.mockImplementation(() => {});

    render(
      <MemoryRouter initialEntries={["/book-view"]}>
        <Routes>
          <Route path="/book-view" element={<Navigation />} />
        </Routes>
      </MemoryRouter>,
    );

    // 키워드 입력 없이 바로 검색 버튼 클릭
    const searchButton = await screen.findByRole("button", { name: /검색/i });
    fireEvent.click(searchButton);

    // search 요청이 한 번도 발생하지 않아야 함
    const searchCalls = Common.rawJsonGetReq.mock.calls.filter((c) =>
      c[0].includes("search"),
    );
    expect(searchCalls.length).toBe(0);
  });

  it("handleLoadMore는 keyword가 없으면 즉시 반환한다", async () => {
    // line 113: !searchKeyword 브랜치 (early return)
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ status: "success", result: { role: "admin" } }),
    });

    Common.rawJsonGetReq.mockImplementation(() => {});

    let loadMoreFn;
    const LoadMoreConsumer = () => {
      const { useOutletContext } = require("react-router-dom");
      const ctx = useOutletContext();
      loadMoreFn = ctx.handleLoadMore;
      return <div>Outlet Content</div>;
    };

    render(
      <MemoryRouter initialEntries={["/book-view"]}>
        <Routes>
          <Route path="/book-view" element={<Navigation />}>
            <Route index element={<LoadMoreConsumer />} />
          </Route>
        </Routes>
      </MemoryRouter>,
    );

    await waitFor(() => {
      expect(loadMoreFn).toBeDefined();
    });

    // 검색 키워드 없이 loadMore 호출 → 즉시 반환, search 요청 없음
    loadMoreFn();
    const searchCalls = Common.rawJsonGetReq.mock.calls.filter((c) =>
      c[0].includes("search"),
    );
    expect(searchCalls.length).toBe(0);
  });

  it("handleLoadMore 성공 응답에 result가 없으면 append를 건너뛴다", async () => {
    // line 119: data.status === "success" && data.result 에서 result falsy 브랜치
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ status: "success", result: { role: "admin" } }),
    });

    let loadMoreFn;
    Common.rawJsonGetReq.mockImplementation((url, resolve) => {
      if (url.includes("search")) {
        resolve({
          status: "success",
          result: [{ id: 1, title: "Book 1" }],
          total: 20,
        });
      }
    });

    const LoadMoreConsumer = () => {
      const { useOutletContext } = require("react-router-dom");
      const ctx = useOutletContext();
      loadMoreFn = ctx.handleLoadMore;
      return <div>Outlet Content</div>;
    };

    render(
      <MemoryRouter initialEntries={["/book-view"]}>
        <Routes>
          <Route path="/book-view" element={<Navigation />}>
            <Route index element={<LoadMoreConsumer />} />
          </Route>
        </Routes>
      </MemoryRouter>,
    );

    const input = await screen.findByPlaceholderText(/키워드/i);
    fireEvent.change(input, { target: { value: "noappend" } });
    fireEvent.click(screen.getByRole("button", { name: /검색/i }));

    await waitFor(() => {
      expect(Common.rawJsonGetReq).toHaveBeenCalledWith(
        expect.stringContaining("search/noappend"),
        expect.any(Function),
        expect.any(Function),
      );
    });

    // loadMore가 success이지만 result 없음 → append 안 함
    Common.rawJsonGetReq.mockImplementation((url, resolve) => {
      if (url.includes("search")) {
        resolve({ status: "success" });
      }
    });

    await waitFor(() => {
      expect(loadMoreFn).toBeDefined();
    });
    loadMoreFn();

    await waitFor(() => {
      const calls = Common.rawJsonGetReq.mock.calls.filter((c) =>
        c[0].includes("search"),
      );
      expect(calls.length).toBeGreaterThanOrEqual(2);
    });
  });

  it("Google 로그인 성공 시 name/email이 없으면 기본값을 사용한다", async () => {
    // line 210-211: data.name || "Unknown", data.email || "" 폴백 브랜치
    fetch.mockResolvedValueOnce({ ok: false }); // session check fails
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ role: "admin" }), // name/email/picture/expires_in 없음
    });

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    const loginButton = await screen.findByTestId("google-login");
    fireEvent.click(loginButton);

    // role이 있으므로 로그인 상태가 되어 메뉴가 보여야 함
    await waitFor(() => {
      expect(screen.getByText("책 편집")).toBeDefined();
    });
    // expires_in이 없으므로 startProactiveRefresh 호출 안 됨 (line 215 false 브랜치)
    expect(Common.startProactiveRefresh).not.toHaveBeenCalled();
  });

  it("Google 로그인 성공 시 expires_in이 있으면 선제 갱신을 시작한다", async () => {
    // line 215: if (data.expires_in) true 브랜치
    fetch.mockResolvedValueOnce({ ok: false }); // session check fails
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({
        role: "admin",
        name: "Admin",
        email: "admin@example.com",
        picture: "http://example.com/p.png",
        expires_in: 1800,
      }),
    });

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    const loginButton = await screen.findByTestId("google-login");
    fireEvent.click(loginButton);

    await waitFor(() => {
      expect(Common.startProactiveRefresh).toHaveBeenCalledWith(1800);
    });
  });

  it("picture가 있으면 아바타 이미지를 렌더링한다", async () => {
    // line 357: picture ? <img> : <FontAwesomeIcon> 의 true 브랜치
    fetch.mockResolvedValueOnce({
      ok: true,
      status: 200,
      json: async () => ({
        status: "success",
        result: {
          role: "admin",
          name: "Test",
          email: "pic@example.com",
          picture: "http://example.com/avatar.png",
        },
      }),
    });

    const { container } = render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    await waitFor(() => {
      expect(screen.getByText("책 편집")).toBeDefined();
    });

    const avatar = container.querySelector("img.rounded-circle");
    expect(avatar).not.toBeNull();
    expect(avatar.getAttribute("src")).toBe("http://example.com/avatar.png");
    expect(avatar.getAttribute("alt")).toBe("pic@example.com");
  });

  it("viewer는 허용 경로(book-view)에서 Outlet을 렌더링한다", async () => {
    // line 279: role === "viewer" && !isViewerAllowedPath 에서 isViewerAllowedPath true 브랜치
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({
        status: "success",
        result: { role: "viewer", name: "V" },
      }),
    });

    Common.rawJsonGetReq.mockImplementation((url, resolve) => {
      if (url.includes("hidden-categories")) {
        resolve({ status: "success", result: [] });
      }
    });

    render(
      <MemoryRouter initialEntries={["/book-view"]}>
        <Routes>
          <Route path="/book-view" element={<Navigation />}>
            <Route index element={<div>Viewer Outlet</div>} />
          </Route>
        </Routes>
      </MemoryRouter>,
    );

    // 허용 경로이므로 redirect 없이 Outlet 렌더링
    await waitFor(() => {
      expect(screen.getByText("Viewer Outlet")).toBeDefined();
    });
    // admin 전용 메뉴는 보이지 않아야 함
    expect(screen.queryByText("책 편집")).toBeNull();
  });

  // ── 추가 분기 ──

  it("hidden-categories 응답이 success 가 아니면 목록을 갱신하지 않는다", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({
        status: "success",
        result: { role: "viewer", name: "V" },
      }),
    });

    Common.rawJsonGetReq.mockImplementation((url, resolve) => {
      if (url.includes("hidden-categories")) {
        resolve({ status: "error", message: "권한 없음" });
      }
    });

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    await waitFor(() => {
      expect(Common.rawJsonGetReq).toHaveBeenCalledWith(
        expect.stringContaining("hidden-categories"),
        expect.any(Function),
        expect.any(Function),
      );
    });
  });

  it("검색 진행 중에는 검색 버튼에 스피너를 표시한다", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ status: "success", result: { role: "admin" } }),
    });

    // resolve 를 호출하지 않아 검색이 진행 중 상태로 유지된다
    Common.rawJsonGetReq.mockImplementation(() => {});

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    const input = await screen.findByPlaceholderText(/키워드/i);
    fireEvent.change(input, { target: { value: "spinner" } });
    fireEvent.click(screen.getByRole("button", { name: /검색/i }));

    await waitFor(() => {
      expect(document.querySelector(".fa-spinner")).toBeTruthy();
    });
  });

  it("더 보기 응답에 total 이 없으면 0 으로 처리한다", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ status: "success", result: { role: "admin" } }),
    });

    let loadMoreFn;
    Common.rawJsonGetReq.mockImplementation((url, resolve) => {
      if (url.includes("search")) {
        resolve({
          status: "success",
          result: [{ id: 1, title: "B1" }],
          total: 5,
        });
      }
    });

    const LoadMoreConsumer = () => {
      const { useOutletContext } = require("react-router-dom");
      const ctx = useOutletContext();
      loadMoreFn = ctx.handleLoadMore;
      return <div>Outlet Content</div>;
    };

    render(
      <MemoryRouter initialEntries={["/book-view"]}>
        <Routes>
          <Route path="/book-view" element={<Navigation />}>
            <Route index element={<LoadMoreConsumer />} />
          </Route>
        </Routes>
      </MemoryRouter>,
    );

    const input = await screen.findByPlaceholderText(/키워드/i);
    fireEvent.change(input, { target: { value: "notot" } });
    fireEvent.click(screen.getByRole("button", { name: /검색/i }));

    await waitFor(() => expect(loadMoreFn).toBeDefined());

    // total 없는 응답으로 더 보기
    Common.rawJsonGetReq.mockImplementation((url, resolve) => {
      if (url.includes("search")) {
        resolve({ status: "success", result: [{ id: 2, title: "B2" }] });
      }
    });
    loadMoreFn();

    await waitFor(() => {
      const calls = Common.rawJsonGetReq.mock.calls.filter((c) =>
        c[0].includes("search"),
      );
      expect(calls.length).toBeGreaterThanOrEqual(2);
    });
  });

  it("window.__ENV__ 가 없으면 빌드타임 클라이언트 ID 로 폴백한다", async () => {
    delete window.__ENV__;

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    // clientId 가 없으면 세션 조회를 하지 않는다
    await waitFor(() => {
      expect(fetch).not.toHaveBeenCalledWith("/api/auth/me", expect.anything());
    });
  });

  describe("검색 카테고리 목록 재적재", () => {
    function CategoryHarness() {
      const context = useOutletContext();
      const navigate = useNavigate();
      return (
        <>
          <span data-testid="categories">
            {context.searchCategories.join("|")}
          </span>
          <span data-testid="selected">{context.selectedSearchCategory}</span>
          <button
            type="button"
            onClick={() => context.handleSearchCategoryChange("과학")}
          >
            과학 선택
          </button>
          <button type="button" onClick={() => navigate("/comics-view")}>
            만화로
          </button>
          <button type="button" onClick={() => navigate("/book-view")}>
            책으로
          </button>
        </>
      );
    }

    const renderHarness = () =>
      render(
        <MemoryRouter initialEntries={["/book-view"]}>
          <Routes>
            <Route element={<Navigation />}>
              <Route path="/book-view" element={<CategoryHarness />} />
              <Route path="/comics-view" element={<CategoryHarness />} />
            </Route>
          </Routes>
        </MemoryRouter>,
      );

    beforeEach(() => {
      fetch.mockResolvedValueOnce({
        ok: true,
        json: async () => ({ status: "success", result: { role: "admin" } }),
      });
    });

    it("재적재한 목록에 없는 선택값은 해제하고, 실패 응답과 오류는 목록을 비운다", async () => {
      const responses = {
        "/categories": (resolve) =>
          resolve({ status: "success", result: { 과학: 1, 소설: 2 } }),
        "/comics/categories": (resolve) =>
          resolve({ status: "success", result: { 만화: 1 } }),
      };
      Common.rawJsonGetReq.mockImplementation((url, resolve, reject) => {
        if (url.endsWith("/categories")) responses[url](resolve, reject);
      });

      renderHarness();
      await waitFor(() =>
        expect(screen.getByTestId("categories").textContent).toBe("과학|소설"),
      );
      fireEvent.click(screen.getByText("과학 선택"));
      expect(screen.getByTestId("selected").textContent).toBe("과학");

      fireEvent.click(screen.getByText("만화로"));
      await waitFor(() =>
        expect(screen.getByTestId("categories").textContent).toBe("만화"),
      );
      expect(screen.getByTestId("selected").textContent).toBe("");

      responses["/categories"] = (resolve) => resolve({ status: "error" });
      fireEvent.click(screen.getByText("책으로"));
      await waitFor(() =>
        expect(screen.getByTestId("categories").textContent).toBe(""),
      );

      responses["/comics/categories"] = (_resolve, reject) => reject(new Error("x"));
      const callsBefore = Common.rawJsonGetReq.mock.calls.length;
      fireEvent.click(screen.getByText("만화로"));
      await waitFor(() =>
        expect(Common.rawJsonGetReq.mock.calls.length).toBeGreaterThan(callsBefore),
      );
      expect(screen.getByTestId("categories").textContent).toBe("");
    });

    it("성공 응답에 result가 없으면 빈 목록이 된다", async () => {
      Common.rawJsonGetReq.mockImplementation((url, resolve) => {
        if (url === "/categories") resolve({ status: "success" });
      });
      renderHarness();
      await waitFor(() =>
        expect(Common.rawJsonGetReq).toHaveBeenCalledWith(
          "/categories",
          expect.any(Function),
          expect.any(Function),
        ),
      );
      expect(screen.getByTestId("categories").textContent).toBe("");
    });
  });

  it("세션 복원 응답에 role이 없으면 로그인 상태로 바꾸지 않는다", async () => {
    fetch.mockResolvedValueOnce({
      ok: true,
      json: async () => ({ status: "success", result: {} }),
    });

    render(
      <MemoryRouter>
        <Navigation />
      </MemoryRouter>,
    );

    await waitFor(() =>
      expect(fetch).toHaveBeenCalledWith("/api/auth/me", expect.anything()),
    );
    expect(screen.queryByText(/로그아웃/)).toBeNull();
  });

  describe("세션 만료 재로그인 흐름", () => {
    const sessionOk = () =>
      fetch.mockResolvedValueOnce({
        ok: true,
        status: 200,
        json: async () => ({
          status: "success",
          result: { role: "admin", name: "T", email: "t@example.com" },
        }),
      });
    const showTab = () => {
      Object.defineProperty(document, "visibilityState", {
        value: "visible",
        writable: true,
      });
      document.dispatchEvent(new Event("visibilitychange"));
    };
    const renderNav = () =>
      render(
        <MemoryRouter>
          <Navigation />
        </MemoryRouter>,
      );

    it("탭 복귀 refresh 가 실패하면 만료 처리한다", async () => {
      sessionOk();
      Common.refreshOnVisible.mockResolvedValueOnce(false);
      renderNav();
      await waitFor(() => expect(screen.getByText("책 편집")).toBeDefined());
      showTab();
      await waitFor(() =>
        expect(Common.handleSessionExpired).toHaveBeenCalledWith(
          "visibility-refresh",
        ),
      );
    });

    it("디바운스로 건너뛴 refresh(null)는 만료로 보지 않는다", async () => {
      sessionOk();
      Common.refreshOnVisible.mockResolvedValueOnce(null);
      renderNav();
      await waitFor(() => expect(screen.getByText("책 편집")).toBeDefined());
      showTab();
      await Promise.resolve();
      expect(Common.refreshOnVisible).toHaveBeenCalled();
      expect(Common.handleSessionExpired).not.toHaveBeenCalled();
    });

    it("로그아웃 상태에서는 탭 복귀 refresh 를 하지 않는다", async () => {
      fetch.mockResolvedValueOnce({ ok: false, status: 500 });
      renderNav();
      await waitFor(() =>
        expect(screen.getByTestId("google-login")).toBeDefined(),
      );
      showTab();
      expect(Common.refreshOnVisible).not.toHaveBeenCalled();
    });

    it("만료 표시가 있으면 안내하고 로그인 성공 시 지운다", async () => {
      window.sessionStorage.setItem(Common.SESSION_EXPIRED_KEY, "apiReq");
      fetch.mockResolvedValueOnce({ ok: false, status: 500 });
      fetch.mockResolvedValueOnce({
        ok: true,
        json: async () => ({ role: "admin", name: "T", email: "t@e.com" }),
      });
      renderNav();
      await waitFor(() =>
        expect(screen.getByText(/세션이 만료되었습니다/)).toBeDefined(),
      );
      fireEvent.click(screen.getByTestId("google-login"));
      await waitFor(() => expect(screen.getByText("책 편집")).toBeDefined());
      expect(
        window.sessionStorage.getItem(Common.SESSION_EXPIRED_KEY),
      ).toBeNull();
    });

    it("세션 복원에 성공하면 남은 만료 표시를 지운다", async () => {
      window.sessionStorage.setItem(Common.SESSION_EXPIRED_KEY, "apiReq");
      sessionOk();
      renderNav();
      await waitFor(() => expect(screen.getByText("책 편집")).toBeDefined());
      expect(
        window.sessionStorage.getItem(Common.SESSION_EXPIRED_KEY),
      ).toBeNull();
    });

    it("sessionStorage 를 못 쓰면 안내 없이 로그인 화면을 보인다", async () => {
      const spy = vi
        .spyOn(Storage.prototype, "getItem")
        .mockImplementation(() => {
          throw new Error("blocked");
        });
      const removeSpy = vi
        .spyOn(Storage.prototype, "removeItem")
        .mockImplementation(() => {
          throw new Error("blocked");
        });
      sessionOk();
      renderNav();
      await waitFor(() => expect(screen.getByText("책 편집")).toBeDefined());
      expect(screen.queryByText(/세션이 만료되었습니다/)).toBeNull();
      spy.mockRestore();
      removeSpy.mockRestore();
    });

    it("One Tap 자동 선택을 켠다", async () => {
      fetch.mockResolvedValueOnce({ ok: false, status: 500 });
      renderNav();
      const wrapper = await screen.findByTestId("google-login-wrapper");
      expect(wrapper.dataset.oneTap).toBe("true");
      expect(wrapper.dataset.autoSelect).toBe("true");
    });

    it("로그인 실패 원인을 서버에 보고한다", async () => {
      fetch.mockResolvedValueOnce({ ok: false, status: 500 });
      fetch.mockResolvedValueOnce({ ok: false, status: 403 });
      renderNav();
      fireEvent.click(await screen.findByTestId("google-login-error"));
      expect(reportClientError).toHaveBeenCalledWith(
        expect.objectContaining({
          message: "[AUTH_LOGIN_FAILED] stage=google onError",
        }),
      );
      fireEvent.click(screen.getByTestId("google-login"));
      await waitFor(() =>
        expect(reportClientError).toHaveBeenCalledWith(
          expect.objectContaining({
            message: "[AUTH_LOGIN_FAILED] stage=verify status=403",
          }),
        ),
      );
    });
  });
});
