import { useEffect, useState, useCallback, useRef } from "react";
import { Outlet, useLocation, useNavigate, Navigate } from "react-router-dom";
import {
  GoogleOAuthProvider,
  GoogleLogin,
  googleLogout,
} from "@react-oauth/google";
import {
  Alert,
  Button,
  Form,
  FormControl,
  InputGroup,
  Nav,
  Navbar,
  Dropdown,
} from "react-bootstrap";
import { FontAwesomeIcon } from "@fortawesome/react-fontawesome";
import { faSearch, faSpinner, faUser } from "@fortawesome/free-solid-svg-icons";
import {
  rawJsonGetReq,
  getApiUrlPrefix,
  tryRefreshToken,
  refreshOnVisible,
  startProactiveRefresh,
  stopProactiveRefresh,
  handleSessionExpired,
  SESSION_EXPIRED_KEY,
} from "./Common.js";
import { reportClientError } from "./clientLogger.js";
import { isViewerAllowedPath } from "./auth.js";
import "./Navigation.css";
import "./TabStrip.css";

const VIEW_NAV_ITEMS = [
  { href: "/book-view", label: "책" },
  { href: "/book-latest", label: "최신 책" },
  { href: "/comics-view", label: "만화" },
  { href: "/comics-latest", label: "최신 만화" },
];

const ADMIN_NAV_ITEMS = [
  { href: "/book-edit", label: "책 편집" },
  { href: "/comics-edit", label: "만화 편집" },
  { href: "/admin", label: "관리" },
];

function readSessionExpired() {
  try {
    return Boolean(window.sessionStorage.getItem(SESSION_EXPIRED_KEY));
  } catch {
    return false;
  }
}

function reportLoginFailure(stage, detail) {
  reportClientError({
    errorType: "CUSTOM_ERROR",
    message: `[AUTH_LOGIN_FAILED] stage=${stage} ${detail}`,
  });
}

export default function Navigation() {
  /* v8 ignore next 3 -- Vite env fallback depends on the runtime bundle. */
  const clientId =
    window.__ENV__?.["VITE_GOOGLE_CLIENT_ID"] ||
    import.meta.env.VITE_GOOGLE_CLIENT_ID;

  const [sessionLoading, setSessionLoading] = useState(true);
  const [login, setLogin] = useState(false);
  const [role, setRole] = useState(null); // 'admin' | 'viewer' | null
  const [name, setName] = useState("");
  const [email, setEmail] = useState("");
  const [picture, setPicture] = useState("");
  const [sessionExpired, setSessionExpired] = useState(readSessionExpired);
  // visibilitychange 리스너는 마운트 때 한 번 등록되므로 최신 로그인 여부를 ref 로 읽는다.
  const loginRef = useRef(false);
  const [searchKeyword, setSearchKeyword] = useState("");
  const [searchResults, setSearchResults] = useState([]);
  const [hasSearched, setHasSearched] = useState(false);
  const [searchTotal, setSearchTotal] = useState(0);
  const [searchLoading, setSearchLoading] = useState(false);
  const [searchInProgress, setSearchInProgress] = useState(false);
  const [hiddenCategories, setHiddenCategories] = useState([]);
  const [searchCategories, setSearchCategories] = useState([]);
  const [selectedSearchCategory, setSelectedSearchCategory] = useState("");

  const location = useLocation();
  const navigate = useNavigate();
  const isComicsContext = location.pathname.startsWith("/comics-");
  const searchPrefix = isComicsContext ? "/comics" : "";
  const isActiveNavItem = (href) =>
    location.pathname === href || location.pathname.startsWith(`${href}/`);

  // viewer일 때 비노출 카테고리 목록 로드
  useEffect(() => {
    if (role === "viewer") {
      const contentType = isComicsContext ? "comic" : "book";
      setHiddenCategories([]); // 컨텍스트 전환 시 stale 데이터 방지
      rawJsonGetReq(
        `/hidden-categories?content_type=${contentType}`,
        (data) => {
          if (data.status === "success") {
            setHiddenCategories(data.result || []);
          }
        },
        () => {
          setHiddenCategories([]);
        },
      );
    } else {
      setHiddenCategories([]);
    }
  }, [role, isComicsContext]);

  useEffect(() => {
    if (!role) {
      setSearchCategories([]);
      return;
    }
    setSearchCategories([]);
    rawJsonGetReq(
      `${searchPrefix}/categories`,
      (data) => {
        if (data.status !== "success") {
          setSearchCategories([]);
          return;
        }
        const nextCategories = Object.keys(data.result || {})
          .filter((category) => !category.includes("/"))
          .sort((left, right) => left.localeCompare(right, "ko"));
        setSearchCategories(nextCategories);
        setSelectedSearchCategory((category) =>
          category && !nextCategories.includes(category) ? "" : category,
        );
      },
      () => setSearchCategories([]),
    );
  }, [role, searchPrefix]);

  const buildSearchUrl = (keyword, offset, limit, category = selectedSearchCategory) => {
    let url = `${searchPrefix}/search/${encodeURIComponent(keyword)}?offset=${offset}&limit=${limit}`;
    if (category) {
      url += `&category=${encodeURIComponent(category)}`;
    }
    if (hiddenCategories.length > 0) {
      url += `&exclude_categories=${encodeURIComponent(hiddenCategories.join(","))}`;
    }
    return url;
  };

  const executeSearch = (category) => {
    if (searchKeyword) {
      // 홈 화면에서 검색 시 책 조회 페이지로 이동
      if (location.pathname === "/") {
        navigate("/book-view");
      }
      setHasSearched(true);
      setSearchInProgress(true);
      rawJsonGetReq(
        buildSearchUrl(searchKeyword, 0, 10, category),
        (data) => {
          if (data.status === "success") {
            setSearchResults(data.result || []);
            setSearchTotal(data.total || 0);
          } else {
            setSearchResults([]);
            setSearchTotal(0);
          }
          setSearchInProgress(false);
        },
        (error) => {
          console.error(error);
          setSearchResults([]);
          setSearchTotal(0);
          setSearchInProgress(false);
        },
      );
    }
  };

  const handleSearch = () => executeSearch(selectedSearchCategory);

  const handleSearchCategoryChange = (category) => {
    setSelectedSearchCategory(category);
    executeSearch(category);
  };

  const handleLoadMore = useCallback(() => {
    if (searchLoading || !searchKeyword) return;
    setSearchLoading(true);
    const offset = searchResults.length;
    rawJsonGetReq(
      buildSearchUrl(searchKeyword, offset, 10),
      (data) => {
        if (data.status === "success" && data.result) {
          setSearchResults((prev) => [...prev, ...data.result]);
          setSearchTotal(data.total || 0);
        }
        setSearchLoading(false);
      },
      (error) => {
        console.error(error);
        setSearchLoading(false);
      },
    );
    // eslint-disable-next-line react-hooks/exhaustive-deps -- buildSearchUrl은 안정적 helper로 deps에 포함 시 매 렌더마다 재실행 유발 (의도된 누락)
  }, [
    searchKeyword,
    searchResults.length,
    searchLoading,
    hiddenCategories,
    searchPrefix,
    selectedSearchCategory,
  ]);

  useEffect(() => {
    loginRef.current = login;
  }, [login]);

  const clearSessionExpired = () => {
    try {
      window.sessionStorage.removeItem(SESSION_EXPIRED_KEY);
    } catch {
      // 저장소를 못 쓰면 지울 표시도 없다.
    }
    setSessionExpired(false);
  };

  useEffect(() => {
    if (!clientId) {
      console.error(
        "The environment variable VITE_GOOGLE_CLIENT_ID is not set.",
      );
      setSessionLoading(false);
      return;
    }
    const loadSession = async () => {
      try {
        let res = await fetch(getApiUrlPrefix() + "/auth/me", {
          credentials: "include",
        });
        if (res.status === 401) {
          const refreshed = await tryRefreshToken();
          if (!refreshed) return;
          res = await fetch(getApiUrlPrefix() + "/auth/me", {
            credentials: "include",
          });
        }
        if (!res.ok) return;
        const data = await res.json();
        if (data.status === "success" && data.result?.role) {
          setLogin(true);
          setRole(data.result.role);
          setName(data.result.name || "");
          setEmail(data.result.email || "");
          setPicture(data.result.picture || "");
          clearSessionExpired();
          // 세션 복원 성공 시 선제적 갱신 타이머 시작
          startProactiveRefresh(data.result.expires_in || 7200);
        }
      } catch {
        // ignore
      } finally {
        setSessionLoading(false);
      }
    };
    loadSession();

    // 탭이 다시 활성화되면 토큰 상태 확인 후 필요 시 갱신.
    // 여러 탭이 한꺼번에 활성화될 때 각 탭이 refresh 를 쏘면 회전된 토큰이 재제출되어
    // 서버가 재사용으로 오판하므로 디바운스된 진입점을 쓴다.
    // 갱신이 실패하면 화면은 로그인 상태로 남아 있으므로 바로 재로그인 흐름으로 보낸다.
    // 로그아웃 상태에서 만료 처리하면 새로고침이 반복되므로 로그인 중일 때만 시도한다.
    const onVisibilityChange = () => {
      if (document.visibilityState !== "visible" || !loginRef.current) return;
      refreshOnVisible().then((ok) => {
        if (ok === false) handleSessionExpired("visibility-refresh");
      });
    };
    document.addEventListener("visibilitychange", onVisibilityChange);

    return () => {
      document.removeEventListener("visibilitychange", onVisibilityChange);
      stopProactiveRefresh();
    };
  }, [clientId]);

  const onLoginSuccess = async (credentialResponse) => {
    // credentialResponse 자체는 로그로 남기지 않는다. credential 은 /auth/google 에
    // 그대로 제출하면 세션이 발급되는 Google ID Token 이라, 콘솔에 찍히는 순간
    // 재사용 가능한 자격증명이 브라우저 로그에 남는다.
    console.log("Google Login Success");

    try {
      // 백엔드에서 Google ID Token 검증
      const res = await fetch(getApiUrlPrefix() + "/auth/google", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        credentials: "include",
        body: JSON.stringify({ credential: credentialResponse.credential }),
      });

      if (!res.ok) {
        reportLoginFailure("verify", `status=${res.status}`);
        throw new Error(`API Error: ${res.status}`);
      }

      const data = await res.json();
      console.log("Google auth verified:", data);

      if (data.role) {
        setName(data.name || "Unknown");
        setEmail(data.email || "");
        setPicture(data.picture || "");
        setLogin(true);
        setRole(data.role);
        clearSessionExpired();
        if (data.expires_in) startProactiveRefresh(data.expires_in);
      }
    } catch (error) {
      console.error("Error verifying Google token:", error);
      alert("Google 로그인 처리 중 오류가 발생했습니다.");
    }
  };

  const logout = async () => {
    console.log("Logging out...");
    stopProactiveRefresh();
    setLogin(false);
    setRole(null);
    setName("");
    setEmail("");
    setPicture("");

    try {
      await fetch(getApiUrlPrefix() + "/auth/logout", {
        method: "POST",
        credentials: "include",
      });
      /* v8 ignore next 3 -- logout network failure is intentionally ignored. */
    } catch {
      // ignore
    }

    googleLogout();
    console.log("Google Logout Completed");
  };

  const renderContent = () => {
    if (sessionLoading) {
      return (
        <div
          className="d-flex justify-content-center align-items-center gap-2 py-5 text-muted"
          role="status"
          aria-live="polite"
        >
          <FontAwesomeIcon icon={faSpinner} spin />
          <span>로그인 상태를 확인하는 중입니다.</span>
        </div>
      );
    }

    if (!login) {
      return (
        <div
          style={{
            display: "flex",
            flexDirection: "column",
            justifyContent: "center",
            alignItems: "center",
            gap: "1rem",
            minHeight: "calc(100vh - 56px)",
          }}
        >
          {sessionExpired && (
            <Alert variant="warning">
              세션이 만료되었습니다. 다시 로그인해 주세요.
            </Alert>
          )}
          {/* One Tap 자동 선택: Google 로그인이 살아 있으면 버튼 없이 다시 로그인한다.
              사용자가 직접 로그아웃하면 googleLogout()이 자동 선택을 끈다. */}
          <GoogleLogin
            useOneTap
            auto_select
            onSuccess={onLoginSuccess}
            onError={() => {
              reportLoginFailure("google", "onError");
              alert("Google 로그인 실패");
            }}
            theme="filled_blue"
            size="large"
            shape="pill"
            text="signin_with"
            locale="ko"
          />
        </div>
      );
    }

    /* v8 ignore next 5 -- authenticated sessions without role are rejected by session loading. */
    if (!role) {
      return (
        <div>{name}님으로 로그인하셨습니다. 서비스 접근 권한이 없습니다.</div>
      );
    }

    if (role === "viewer" && !isViewerAllowedPath(location.pathname)) {
      return <Navigate to="/" replace />;
    }

    return (
      <Outlet
        context={{
          searchResults,
          hasSearched,
          role,
          searchTotal,
          handleLoadMore,
          searchLoading,
          searchCategories,
          selectedSearchCategory,
          handleSearchCategoryChange,
          searchInProgress,
        }}
      />
    );
  };

  return (
    <GoogleOAuthProvider clientId={clientId}>
      <div>
        <Navbar bg="light" expand="sm" className="textmgmt-navbar">
          <Navbar.Brand href="/">
            <img src="/book.png" alt="Text" width="32" height="32" />
          </Navbar.Brand>
          <Navbar.Toggle aria-controls="basic-navbar-nav" />
          <Navbar.Collapse id="basic-navbar-nav">
            {/* navbar={false} 로 bootstrap 의 navbar-nav 를 떼고 nav 만 받는다.
                그러면 서브탭 띠와 클래스 구성이 같아지고, TabStrip.css 의 짧은
                선택자가 bootstrap 규칙과 경쟁하지 않는다. */}
            <Nav navbar={false} className="textmgmt-top-tabs tab-strip me-auto">
              {role &&
                VIEW_NAV_ITEMS.map((item) => (
                  <Nav.Link
                    key={item.href}
                    href={item.href}
                    active={isActiveNavItem(item.href)}
                    className="textmgmt-top-tab tab-strip-item"
                  >
                    {item.label}
                  </Nav.Link>
                ))}
              {role === "admin" &&
                ADMIN_NAV_ITEMS.map((item) => (
                  <Nav.Link
                    key={item.href}
                    href={item.href}
                    active={isActiveNavItem(item.href)}
                    className="textmgmt-top-tab tab-strip-item"
                  >
                    {item.label}
                  </Nav.Link>
                ))}
            </Nav>
            <div className="d-flex align-items-center ms-auto">
              {role && (
                <Form
                  onSubmit={(e) => {
                    e.preventDefault();
                    handleSearch();
                  }}
                  className="me-2"
                >
                  <InputGroup size="sm">
                    <FormControl
                      type="text"
                      placeholder="키워드"
                      className="mr-sm-2"
                      style={{ maxWidth: "180px" }}
                      value={searchKeyword}
                      onChange={(e) => setSearchKeyword(e.target.value)}
                    />
                    <Button
                      type="button"
                      variant="outline-success"
                      size="sm"
                      onClick={handleSearch}
                      disabled={searchInProgress}
                    >
                      검색
                      <FontAwesomeIcon
                        icon={searchInProgress ? faSpinner : faSearch}
                        spin={searchInProgress}
                      />
                    </Button>
                  </InputGroup>
                </Form>
              )}
              {login && (
                <Dropdown align="end">
                  <Dropdown.Toggle
                    as="div"
                    style={{ cursor: "pointer", display: "inline-block" }}
                  >
                    {picture ? (
                      <img
                        src={picture}
                        alt={email}
                        title={email}
                        width="30"
                        height="30"
                        className="rounded-circle"
                        style={{ border: "1px solid #cccccc" }}
                      />
                    ) : (
                      <FontAwesomeIcon icon={faUser} size="lg" />
                    )}
                  </Dropdown.Toggle>
                  <Dropdown.Menu>
                    <Dropdown.Item onClick={() => navigate("/history")}>
                      기록
                    </Dropdown.Item>
                    <Dropdown.Item onClick={logout}>로그아웃</Dropdown.Item>
                  </Dropdown.Menu>
                </Dropdown>
              )}
            </div>
          </Navbar.Collapse>
        </Navbar>

        <div className="container ps-0">{renderContent()}</div>
      </div>
    </GoogleOAuthProvider>
  );
}
