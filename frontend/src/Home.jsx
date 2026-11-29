import { useEffect, useState } from "react";
import { Link, useOutletContext } from "react-router-dom";
import PropTypes from "prop-types";

import { rawJsonGetReq } from "./Common.js";
import { CoverThumb } from "./CoverGrid.jsx";

// vite define이 박는 빌드 ID(__APP_BUILD_ID__, 이미지 태그와 같은 값)를 보여
// 각 브라우저가 실제로 최신 배포를 받았는지 확인할 수 있게 한다.
/* global __APP_BUILD_ID__ */
const BUILD_ID = typeof __APP_BUILD_ID__ !== "undefined" ? __APP_BUILD_ID__ : "dev";

// 유형별 API prefix와 보기 화면 경로. 커버 목록(LatestBooks)과 같은 규칙이다.
const CONTENT_ROUTES = {
    book: { apiPrefix: "", viewBasePath: "/book-view" },
    comic: { apiPrefix: "/comics", viewBasePath: "/comics-view" },
};

/** 로그인한 사용자가 마지막으로 연 책 또는 만화 1권. 이력이 없으면 아무것도 그리지 않는다. */
function RecentView({ role }) {
    const [latest, setLatest] = useState(null);

    useEffect(() => {
        if (!role) return;
        rawJsonGetReq(
            "/view-history/latest",
            (data) => setLatest(data?.status === "success" ? data.result : null),
            () => setLatest(null),
        );
    }, [role]);

    const routes = CONTENT_ROUTES[latest?.content_type];
    const book = latest?.book;
    if (!routes || !book?.book_id) return null;

    const category = book.category || "_root";
    return (
        <section className="text-center mt-5" data-testid="recent-view">
            <h2 className="h4 mb-3">최근 조회</h2>
            <Link
                to={`${routes.viewBasePath}/${book.book_id}?category=${encodeURIComponent(category)}`}
                className="cover-grid-card d-inline-block"
                style={{ width: "var(--cover-card-width)" }}
                title={book.title}
                aria-label={book.title}
            >
                <div className="cover-grid-cover">
                    <CoverThumb book={book} apiPrefix={routes.apiPrefix} />
                </div>
            </Link>
        </section>
    );
}

RecentView.propTypes = {
    role: PropTypes.string,
};

export default function Home() {
    const { role } = useOutletContext();

    useEffect(() => {
        if (role) {
            fetch('/wake').catch(() => {});
        }
    }, [role]);

    return (
        <div>
            <div className="jumbotron jumbotron-fluid">
                <div className="container mt-3 ms-3">
                    <h1 className="display-5">우진은채네 책방</h1>
                    <p className="lead">책과 만화가 함께하는 책방에 오신 것을 환영합니다.</p>
                </div>
            </div>
            <RecentView role={role} />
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
