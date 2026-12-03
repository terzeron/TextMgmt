import { useEffect, useState } from "react";
import { useOutletContext } from "react-router-dom";
import PropTypes from "prop-types";

import { rawJsonGetReq } from "./Common.js";
import { CoverCard } from "./CoverGrid.jsx";

// vite define이 박는 빌드 ID(__APP_BUILD_ID__, 이미지 태그와 같은 값)를 보여
// 각 브라우저가 실제로 최신 배포를 받았는지 확인할 수 있게 한다.
/* global __APP_BUILD_ID__ */
const BUILD_ID = typeof __APP_BUILD_ID__ !== "undefined" ? __APP_BUILD_ID__ : "dev";

// 유형별 API prefix와 보기 화면 경로. 커버 목록(LatestBooks)과 같은 규칙이다.
const CONTENT_TYPES = [
    { key: "book", apiPrefix: "", viewBasePath: "/book-view" },
    { key: "comic", apiPrefix: "/comics", viewBasePath: "/comics-view" },
];

// 최신 등록에서 유형마다 보여 줄 권 수. 만화는 대표 권의 커버 캐시 파일이 있는 작품만 받는다.
const LATEST_COUNT = 2;
const LATEST_URLS = {
    book: `/latest?limit=${LATEST_COUNT}`,
    comic: `/comics/latest?limit=${LATEST_COUNT}&covered=true`,
};

/** 최신 책 탭과 같은 커버 그리드. 책을 먼저, 만화를 다음에 둔다. 보여 줄 책이 없으면 섹션을 그리지 않는다. */
function CoverShelf({ title, testId, booksByType }) {
    const cards = CONTENT_TYPES.flatMap((type) =>
        (booksByType[type.key] || []).filter((book) => book?.book_id).map((book) => ({ type, book })),
    );
    if (cards.length === 0) return null;
    return (
        <section className="mt-5" data-testid={testId}>
            <h2 className="h4 mb-3">{title}</h2>
            <div className="cover-grid">
                {cards.map(({ type, book }) => (
                    <CoverCard key={`${type.key}-${book.book_id}`} book={book} apiPrefix={type.apiPrefix} viewBasePath={type.viewBasePath} />
                ))}
            </div>
        </section>
    );
}

CoverShelf.propTypes = {
    title: PropTypes.string.isRequired,
    testId: PropTypes.string.isRequired,
    booksByType: PropTypes.object.isRequired,
};

/** 로그인한 사용자가 마지막으로 연 책 1권과 만화 1권. */
function useRecentViews(role) {
    const [booksByType, setBooksByType] = useState({});
    useEffect(() => {
        if (!role) return;
        rawJsonGetReq(
            "/view-history/latest",
            (data) => {
                const result = data?.status === "success" && data.result ? data.result : {};
                setBooksByType({ book: [result.book], comic: [result.comic] });
            },
            () => setBooksByType({}),
        );
    }, [role]);
    return booksByType;
}

/** 최신 등록 책과 만화. 만화는 작품마다 대표(첫) 권이고, 서버가 1권을 우선해 고른다. */
function useLatestRegistered(role) {
    const [booksByType, setBooksByType] = useState({});
    useEffect(() => {
        if (!role) return;
        for (const type of CONTENT_TYPES) {
            rawJsonGetReq(
                LATEST_URLS[type.key],
                (data) => {
                    const books = data?.status === "success" && Array.isArray(data.result) ? data.result.slice(0, LATEST_COUNT) : [];
                    setBooksByType((previous) => ({ ...previous, [type.key]: books }));
                },
                () => setBooksByType((previous) => ({ ...previous, [type.key]: [] })),
            );
        }
    }, [role]);
    return booksByType;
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
                {/* .container는 App.css에서 min-width 100%라 바깥 margin을 더하면 화면 폭을 넘는다.
                    여백은 안쪽 padding으로 좌우 대칭으로 둔다. */}
                <div className="mt-3 px-3 pb-5">
                    <h1 className="display-5">우진은채네 책방</h1>
                    <p className="lead">책과 만화가 함께하는 책방에 오신 것을 환영합니다.</p>
                    <CoverShelf title="최근 조회" testId="recent-view" booksByType={recentViews} />
                    <CoverShelf title="최신 등록" testId="latest-registered" booksByType={latestRegistered} />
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
