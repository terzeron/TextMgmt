import { useEffect, useState } from "react";
import { Link, useOutletContext } from "react-router-dom";
import PropTypes from "prop-types";

import { rawJsonGetReq } from "./Common.js";
import { CoverThumb, CoverTitle } from "./CoverGrid.jsx";

// vite define이 박는 빌드 ID(__APP_BUILD_ID__, 이미지 태그와 같은 값)를 보여
// 각 브라우저가 실제로 최신 배포를 받았는지 확인할 수 있게 한다.
/* global __APP_BUILD_ID__ */
const BUILD_ID = typeof __APP_BUILD_ID__ !== "undefined" ? __APP_BUILD_ID__ : "dev";

// 유형별 이름, API prefix, 보기 화면 경로. 커버 목록(LatestBooks)과 같은 규칙이다.
const CONTENT_TYPES = [
    { key: "book", label: "책", apiPrefix: "", viewBasePath: "/book-view" },
    { key: "comic", label: "만화", apiPrefix: "/comics", viewBasePath: "/comics-view" },
];

/** 유형별 표지 한 장씩. 보여 줄 책이 하나도 없으면 섹션을 그리지 않는다. */
function CoverShelf({ title, testId, books }) {
    const shown = CONTENT_TYPES.filter((type) => books[type.key]?.book_id);
    if (shown.length === 0) return null;
    return (
        <section className="mt-5" data-testid={testId}>
            <h2 className="h4 mb-3">{title}</h2>
            <div className="d-flex gap-4">
                {shown.map((type) => {
                    const book = books[type.key];
                    const category = book.category || "_root";
                    return (
                        <div key={type.key} data-testid={`${testId}-${type.key}`}>
                            <div className="small text-muted mb-1">{type.label}</div>
                            <Link
                                to={`${type.viewBasePath}/${book.book_id}?category=${encodeURIComponent(category)}`}
                                className="cover-grid-card d-block"
                                style={{ width: "var(--cover-card-width)" }}
                                title={book.title}
                                aria-label={book.title}
                            >
                                <div className="cover-grid-cover">
                                    <CoverThumb book={book} apiPrefix={type.apiPrefix} />
                                </div>
                                <CoverTitle book={book} />
                            </Link>
                        </div>
                    );
                })}
            </div>
        </section>
    );
}

CoverShelf.propTypes = {
    title: PropTypes.string.isRequired,
    testId: PropTypes.string.isRequired,
    books: PropTypes.object.isRequired,
};

/** 로그인한 사용자가 마지막으로 연 책 1권과 만화 1권. */
function useRecentViews(role) {
    const [books, setBooks] = useState({});
    useEffect(() => {
        if (!role) return;
        rawJsonGetReq(
            "/view-history/latest",
            (data) => setBooks(data?.status === "success" && data.result ? data.result : {}),
            () => setBooks({}),
        );
    }, [role]);
    return books;
}

/** 최신 등록 책 1권과 최신 등록 만화 작품의 대표(첫) 권. 만화 대표 권은 서버가 1권을 우선해 고른다. */
function useLatestRegistered(role) {
    const [books, setBooks] = useState({});
    useEffect(() => {
        if (!role) return;
        for (const type of CONTENT_TYPES) {
            rawJsonGetReq(
                `${type.apiPrefix}/latest?limit=1`,
                (data) => {
                    const first = data?.status === "success" && Array.isArray(data.result) ? data.result[0] : null;
                    setBooks((previous) => ({ ...previous, [type.key]: first || null }));
                },
                () => setBooks((previous) => ({ ...previous, [type.key]: null })),
            );
        }
    }, [role]);
    return books;
}

export default function Home() {
    const { role } = useOutletContext();
    const recentViews = useRecentViews(role);
    const latestRegistered = useLatestRegistered(role);

    useEffect(() => {
        if (role) {
            fetch('/wake').catch(() => {});
        }
    }, [role]);

    return (
        <div>
            <div className="jumbotron jumbotron-fluid">
                <div className="container mt-3 ms-3 pb-5">
                    <h1 className="display-5">우진은채네 책방</h1>
                    <p className="lead">책과 만화가 함께하는 책방에 오신 것을 환영합니다.</p>
                    <CoverShelf title="최근 조회" testId="recent-view" books={recentViews} />
                    <CoverShelf title="최신 등록" testId="latest-registered" books={latestRegistered} />
                </div>
            </div>
            <footer
                data-testid="build-id"
                className="text-muted text-center"
                style={{
                    fontSize: "12px",
                    padding: "4px 8px",
                    position: "fixed",
                    bottom: 0,
                    left: 0,
                    right: 0,
                    zIndex: 1030,
                }}
            >
                build: {BUILD_ID}
            </footer>
        </div>
    );
}
