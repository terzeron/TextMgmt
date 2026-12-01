// @vitest-environment jsdom
import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import {
  render,
  screen,
  cleanup,
  waitFor,
  within,
} from "@testing-library/react";

const { mockJsonGetReq } = vi.hoisted(() => ({ mockJsonGetReq: vi.fn() }));

vi.mock("../src/Common", () => ({
  jsonGetReq: mockJsonGetReq,
  getApiUrlPrefix: () => "",
}));

import History from "../src/History";

function resolveWith(result) {
  return (url, payload, resolve, reject, final) => {
    resolve(result);
    if (final) final();
  };
}

const cards = (section) => [
  ...section.querySelectorAll(".cover-grid > a.cover-grid-card"),
];

describe("History", () => {
  beforeEach(() => {
    mockJsonGetReq.mockReset();
  });

  afterEach(() => {
    cleanup();
  });

  it("최근 기록을 요청하고 책과 만화를 각 제목 아래 표지 카드로 보여 준다", async () => {
    const novel = {
      book_id: 7,
      title: "책 제목",
      category: "소설",
      file_type: "epub",
    };
    const workCover = {
      book_id: 30,
      title: "작품 1권",
      category: "1_웹툰/작품",
      file_type: "epub",
    };
    const lastVolume = {
      book_id: 33,
      title: "작품 4권",
      category: "1_웹툰/작품",
      file_type: "pdf",
      display_title: "작품",
      cover: workCover,
    };
    mockJsonGetReq.mockImplementation(
      resolveWith({ book: [novel], comic: [lastVolume] }),
    );

    render(<History />);

    expect(mockJsonGetReq.mock.calls[0][0]).toBe("/view-history/recent");
    const books = screen.getByTestId("history-book");
    const comics = screen.getByTestId("history-comic");
    expect(
      within(books).getByRole("heading", { level: 3, name: "최근 읽은 책" }),
    ).toBeDefined();
    expect(
      within(comics).getByRole("heading", { level: 3, name: "최근 본 만화" }),
    ).toBeDefined();
    const [bookCard] = cards(books);
    expect(bookCard.getAttribute("href")).toBe(
      "/book-view/7?category=%EC%86%8C%EC%84%A4",
    );
    const [comicCard] = cards(comics);
    expect(comicCard.getAttribute("href")).toBe(
      "/comics-view/33?category=1_%EC%9B%B9%ED%88%B0%2F%EC%9E%91%ED%92%88",
    );
    await waitFor(() =>
      expect(comicCard.querySelector("img").getAttribute("src")).toMatch(
        /\/comics\/cover\/30\?/,
      ),
    );
  });

  it("빈 유형은 안내 문구를 보여 준다", () => {
    mockJsonGetReq.mockImplementation(resolveWith({}));

    render(<History />);

    expect(
      within(screen.getByTestId("history-book")).getByText(
        "최근 읽은 책이 없습니다.",
      ),
    ).toBeDefined();
    expect(
      within(screen.getByTestId("history-comic")).getByText(
        "최근 본 만화가 없습니다.",
      ),
    ).toBeDefined();
  });

  it("요청이 실패하면 오류만 보여 주고 카드와 빈 문구를 그리지 않는다", () => {
    mockJsonGetReq.mockImplementation(
      (url, payload, resolve, reject, final) => {
        reject(new Error("fail"));
        final();
      },
    );

    const { container } = render(<History />);

    expect(screen.getByRole("alert").textContent).toContain(
      "최근 기록을 불러오지 못했습니다.",
    );
    expect(container.querySelector(".cover-grid-card")).toBeNull();
    expect(screen.queryByText("최근 읽은 책이 없습니다.")).toBeNull();
  });

  it("응답 전에는 섹션마다 로딩 문구를 보여 준다", () => {
    mockJsonGetReq.mockImplementation(() => {});

    render(<History />);

    expect(
      within(screen.getByTestId("history-book")).getByText("로딩 중..."),
    ).toBeDefined();
    expect(
      within(screen.getByTestId("history-comic")).getByText("로딩 중..."),
    ).toBeDefined();
    expect(screen.queryByText("최근 읽은 책이 없습니다.")).toBeNull();
  });
});
