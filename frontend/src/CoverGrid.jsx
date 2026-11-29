import "./CoverGrid.css";

import { useEffect, useRef, useState } from "react";
import PropTypes from "prop-types";

import { getApiUrlPrefix } from "./Common.js";
import { coverThumbProps, markTallCover } from "./coverImageFit.js";
import { coverRequestQueue } from "./coverRequestQueue.js";

/* global __COVER_VERSION__ */
// 요청 queue에 한 번에 추가하는 카드 수를 제한한다.
export const COVER_BATCH_SIZE = 10;
// 서버가 커버를 만들 수 있는 포맷. 나머지는 요청 없이 포맷명 박스로 그린다.
const COVER_FILE_TYPES = new Set(["epub", "pdf"]);
const COVER_VERSION =
  typeof __COVER_VERSION__ !== "undefined" ? __COVER_VERSION__ : "dev";

function CoverImage({ src, fileType, onFail }) {
  const [failed, setFailed] = useState(false);
  const imageRef = useRef(null);
  const onFailRef = useRef(onFail);
  onFailRef.current = onFail;

  useEffect(() => {
    const image = imageRef.current;
    if (!src || !image) return undefined;
    setFailed(false);
    let disposed = false;
    const cancel = coverRequestQueue.enqueue(
      () =>
        new Promise((resolve) => {
          const finish = () => {
            image.removeEventListener("load", onLoad);
            image.removeEventListener("error", onError);
            resolve();
          };
          const onLoad = () => {
            finish();
          };
          const onError = () => {
            if (!disposed) {
              // 대체할 다음 권이 있으면 부모가 src를 바꿔 다시 그린다. 없으면 포맷명 박스로 바꾼다.
              if (onFailRef.current) onFailRef.current();
              else setFailed(true);
            }
            finish();
          };
          image.addEventListener("load", onLoad);
          image.addEventListener("error", onError);
          const thumbAttributes = coverThumbProps(src);
          image.setAttribute("srcset", thumbAttributes.srcSet);
          image.setAttribute("src", thumbAttributes.src);
        }),
    );
    return () => {
      disposed = true;
      cancel();
    };
  }, [src]);

  if (!src || failed) {
    return (
      <div className="cover-grid-placeholder">
        {(fileType || "?").toUpperCase()}
      </div>
    );
  }
  return (
    <img
      ref={imageRef}
      className="cover-grid-image"
      alt=""
      onLoad={markTallCover}
    />
  );
}

CoverImage.propTypes = {
  src: PropTypes.string,
  fileType: PropTypes.string,
  onFail: PropTypes.func,
};

function coverSource(book, apiPrefix) {
  // ID를 재사용해도 브라우저가 이전 책의 이미지를 쓰지 않도록 원본 경로도 구분한다.
  return COVER_FILE_TYPES.has(book.file_type || "")
    ? `${getApiUrlPrefix()}${apiPrefix}/cover/${book.book_id}?v=${COVER_VERSION}${
        book.updated_time
          ? `&u=${encodeURIComponent(book.updated_time)}`
          : ""
      }${book.file_path ? `&path=${encodeURIComponent(book.file_path)}` : ""}`
    : null;
}

// 작품 디렉터리 이름(display_title)을 우선하고, 앞의 "번호 [작가]" 접두어는 떼어 보여 준다.
function coverDisplayTitle(book) {
  const filename =
    (book.file_path || "").split("/").pop() || book.title || "Unknown";
  const rawTitle = book.display_title || book.title || filename;
  return rawTitle.replace(/^(?:\d+\s+)?\[[^\]]+\]\s+/, "") || rawTitle;
}

/** 표지 아래 작품명. 커버 카드와 같은 규칙으로 제목을 정리한다. */
export function CoverTitle({ book }) {
  return <div className="cover-grid-title">{coverDisplayTitle(book)}</div>;
}

CoverTitle.propTypes = {
  book: PropTypes.object.isRequired,
};

/** 책 한 권의 표지. 카드 밖(첫 화면 최근 조회 등)에서 표지만 그릴 때 쓴다. */
export function CoverThumb({ book, apiPrefix }) {
  const src = coverSource(book, apiPrefix);
  return <CoverImage key={src} src={src} fileType={book.file_type || ""} />;
}

CoverThumb.propTypes = {
  book: PropTypes.object.isRequired,
  apiPrefix: PropTypes.string.isRequired,
};

/**
 * 커버 카드 한 장. 서버가 준 fallbacks는 같은 작품의 다른 권이다.
 * 대표 권의 커버를 못 받으면 다음 권으로 차례로 넘어가고, 링크도 보이는 권을 연다.
 */
function CoverCard({ book, apiPrefix, viewBasePath }) {
  const [candidateIndex, setCandidateIndex] = useState(0);
  const candidates = [
    book,
    ...(Array.isArray(book.fallbacks) ? book.fallbacks : []),
  ];
  const shown = candidates[Math.min(candidateIndex, candidates.length - 1)];
  const hasNextCandidate = candidateIndex < candidates.length - 1;
  const displayTitle = coverDisplayTitle(book);
  const category = shown.category || "_root";
  const fileType = shown.file_type || "";
  const coverSrc = coverSource(shown, apiPrefix);
  return (
    <a
      className="cover-grid-card"
      href={`${viewBasePath}/${shown.book_id}?category=${encodeURIComponent(category)}`}
      target="_blank"
      rel="noopener noreferrer"
      title={displayTitle}
    >
      <div className="cover-grid-cover">
        <CoverImage
          key={coverSrc}
          src={coverSrc}
          fileType={fileType}
          onFail={
            hasNextCandidate
              ? () => setCandidateIndex((index) => index + 1)
              : undefined
          }
        />
      </div>
      <div className="cover-grid-title">{displayTitle}</div>
    </a>
  );
}

CoverCard.propTypes = {
  book: PropTypes.object.isRequired,
  apiPrefix: PropTypes.string.isRequired,
  viewBasePath: PropTypes.string.isRequired,
};

/**
 * @param {object}   props
 * @param {Array}    props.results - 지금까지 받은 책 목록
 * @param {boolean}  [props.hasMore] - 서버에 이어받을 페이지가 더 있는지
 * @param {function} [props.onLoadMore] - 끝이 화면에 들어오면 다음 서버 페이지를 부른다
 * @param {boolean}  [props.loading] - 서버 페이지를 받는 중이면 중복 호출을 막는다
 * @param {*}        [props.resetKey] - 바뀌면 그린 개수를 처음으로 되돌린다. 없으면 results가 바뀔 때마다 되돌린다
 */
export default function CoverGrid({
  results,
  basePath,
  hasMore = false,
  onLoadMore,
  loading = false,
  resetKey,
}) {
  const [visibleCount, setVisibleCount] = useState(COVER_BATCH_SIZE);
  const sentinelRef = useRef(null);
  const hasHiddenResults = visibleCount < results.length;
  const hasServerPage = hasMore && typeof onLoadMore === "function";
  const needsSentinel = hasHiddenResults || hasServerPage;
  // 서버 페이지가 이어붙을 때마다 results 참조가 바뀐다. 그때 그린 개수를 되돌리면 목록이 접히므로
  // 이어받는 쪽은 resetKey(디렉토리 등)로만 되돌린다.
  const resetToken = resetKey === undefined ? results : resetKey;
  const onLoadMoreRef = useRef(onLoadMore);
  onLoadMoreRef.current = onLoadMore;

  useEffect(() => {
    setVisibleCount(COVER_BATCH_SIZE);
  }, [resetToken]);

  useEffect(() => {
    if (!needsSentinel) return undefined;
    if (typeof IntersectionObserver === "undefined") {
      setVisibleCount(results.length);
      if (hasServerPage && !loading) onLoadMoreRef.current();
      return undefined;
    }
    // 묶음이 늘 때마다 다시 관찰한다. 새 묶음을 그린 뒤에도 끝이 화면 안이면 곧바로 다음 묶음을 부른다.
    const observer = new IntersectionObserver(
      (entries) => {
        if (!entries.some((entry) => entry.isIntersecting)) return;
        if (hasHiddenResults) {
          setVisibleCount((count) => count + COVER_BATCH_SIZE);
        } else if (hasServerPage && !loading) {
          onLoadMoreRef.current();
        }
      },
      { rootMargin: "200px" },
    );
    observer.observe(sentinelRef.current);
    return () => observer.disconnect();
  }, [
    needsSentinel,
    hasHiddenResults,
    hasServerPage,
    loading,
    visibleCount,
    results.length,
  ]);

  const apiPrefix = basePath.startsWith("/comics") ? "/comics" : "";
  const viewBasePath = basePath.replace("-edit", "-view");

  return (
    <>
      <div className="cover-grid">
        {results.slice(0, visibleCount).map((book) => (
          <CoverCard
            key={book.book_id}
            book={book}
            apiPrefix={apiPrefix}
            viewBasePath={viewBasePath}
          />
        ))}
      </div>
      {needsSentinel && (
        <div ref={sentinelRef} className="cover-grid-sentinel" />
      )}
    </>
  );
}

CoverGrid.propTypes = {
  results: PropTypes.array.isRequired,
  basePath: PropTypes.string.isRequired,
  hasMore: PropTypes.bool,
  onLoadMore: PropTypes.func,
  loading: PropTypes.bool,
  resetKey: PropTypes.any,
};
