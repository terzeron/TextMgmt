import { useEffect, useState } from "react";

import "bootstrap/dist/css/bootstrap.min.css";
import { Alert } from "react-bootstrap";

import { jsonGetReq } from "./Common";
import CoverGrid from "./CoverGrid";

const SECTIONS = [
  {
    key: "book",
    title: "최근 읽은 책",
    basePath: "/book-view",
    empty: "최근 읽은 책이 없습니다.",
  },
  {
    key: "comic",
    title: "최근 본 만화",
    basePath: "/comics-view",
    empty: "최근 본 만화가 없습니다.",
  },
];

/** 로그인한 사용자가 최근에 연 책과 만화를 유형별로 표지 카드로 보여 준다. */
export default function History() {
  const [views, setViews] = useState({ book: [], comic: [] });
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");

  useEffect(() => {
    jsonGetReq(
      "/view-history/recent",
      null,
      (result) => {
        setViews({ book: result?.book || [], comic: result?.comic || [] });
      },
      () => setError("최근 기록을 불러오지 못했습니다."),
      () => setLoading(false),
    );
  }, []);

  return (
    <div className="mt-3">
      {error && <Alert variant="danger">{error}</Alert>}
      {SECTIONS.map(({ key, title, basePath, empty }) => (
        <section key={key} data-testid={`history-${key}`}>
          <h3>{title}</h3>
          {loading && <p className="text-muted">로딩 중...</p>}
          {!loading &&
            !error &&
            (views[key].length === 0 ? (
              <p className="text-muted">{empty}</p>
            ) : (
              <CoverGrid results={views[key]} basePath={basePath} />
            ))}
        </section>
      ))}
    </div>
  );
}
