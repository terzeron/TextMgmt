//! `BookManagerApi`(라우트가 쓰는 facade) 구현. inherent 메서드에 이어 줄 뿐 로직은 두지 않는다.
//!
//! 이 trait에 메서드가 늘면(`main/traits.rs`) 여기에 구현을 한 줄씩 덧붙인다. 아직 이어 주지 않은 trait 메서드는 trait의 기본 구현
//! (미구현 오류)이 쓰인다.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};

use super::{ApplyCategoryChanges, ProposeCategoryChanges, ReloadProgress};
use super::{BookContent, BookManager, BookManagerApi, BookResponse, CoverPageOpts};
use super::{BookDeletion, CoverPage};
use crate::{ApplyResult, EpubValidation, PdfEditResult, PdfValidation, ProposeResult};
use crate::{CategoryDeletePreview, CategoryDeletion, CategoryRename, MismatchDetails, MismatchReload, MismatchSummary, ReloadedFiles};
use book_model::book_metadata::{Book, BookLookupError, BookPage};
use cover_manager::cover_management::CoverSave;
use search_manager::EsManagerApi;

/// 라우트가 쪽 크기를 정하지 않을 때 쓰는 카테고리 목록 쪽 크기.
const DEFAULT_CATEGORY_PAGE_SIZE: i64 = 500;

#[async_trait]
impl BookManagerApi for BookManager {
    async fn propose_category_changes(&self, request: ProposeCategoryChanges<'_>) -> Result<ProposeResult, String> {
        BookManager::propose_category_changes(
            self,
            request.category,
            Some(request.mappings),
            super::ProposeOptions {
                content_type: Some(request.content_type),
                delay: Some(request.delay),
                use_bookstore: Some(request.use_bookstore),
                use_content_meta: Some(request.use_content_meta),
                on_progress: request.on_progress,
            },
        )
        .await
    }
    async fn apply_category_changes(&self, items: &[Value], allowed_file_paths: &std::collections::HashSet<String>, clean_existing: bool) -> Result<ApplyResult, String> {
        BookManager::apply_category_changes_with(self, items, allowed_file_paths, super::ApplyOptions { clean_existing, ..Default::default() }).await
    }
    async fn apply_category_changes_with(&self, request: ApplyCategoryChanges<'_>) -> Result<ApplyResult, String> {
        BookManager::apply_category_changes_with(
            self,
            request.items,
            request.allowed_file_paths,
            super::ApplyOptions {
                content_type: Some(request.content_type),
                clean_existing: request.clean_existing,
                on_progress: request.on_progress,
                on_item_done: request.on_item_done,
                should_continue: request.should_continue,
            },
        )
        .await
    }
    async fn delete_book(&self, id: i64) -> Result<BookDeletion, String> {
        BookManager::delete_book(self, id).await
    }
    async fn index_single_file(&self, file_path: &str) -> Result<i64, String> {
        BookManager::index_single_file(self, file_path).await
    }
    async fn delete_file(&self, file_path: &str) -> Result<(), String> {
        BookManager::delete_file(self, file_path).await
    }
    async fn reload_category(&self, category: &str, content_type: &str) -> Result<ReloadedFiles, String> {
        BookManager::reload_category(self, category, Some(content_type)).await
    }
    async fn reload_category_mismatch_files(&self, category: &str, content_type: &str, on_progress: Option<ReloadProgress>) -> Result<MismatchReload, String> {
        BookManager::reload_category_mismatch_files_for(self, category, content_type, on_progress.as_deref()).await
    }
    async fn reload_category_mismatches(&self, content_type: &str, on_progress: Option<ReloadProgress>) -> Result<MismatchReload, String> {
        BookManager::reload_category_mismatches_for(self, content_type, on_progress.as_deref()).await
    }
    async fn rename_category(&self, old: &str, new: &str) -> Result<CategoryRename, String> {
        BookManager::rename_category(self, old, new).await
    }
    async fn delete_category(&self, category: &str, delete_files: bool) -> Result<CategoryDeletion, String> {
        BookManager::delete_category(self, category, delete_files).await
    }
    async fn preview_delete_category(&self, category: &str) -> Result<CategoryDeletePreview, String> {
        BookManager::preview_delete_category(self, category).await
    }
    async fn preview_insert_image(&self, url: &str) -> Result<Vec<u8>, String> {
        BookManager::preview_insert_image(self, url).await
    }

    async fn preview_insert_upload(&self, data: &[u8]) -> Result<Vec<u8>, String> {
        BookManager::preview_insert_upload(self, data).await
    }

    async fn delete_pdf_pages(&self, id: i64, pages: &[i64], crops: Option<&[Value]>, splits: Option<&[Value]>, inserts: Option<&[Value]>, order: Option<&[i64]>) -> Result<PdfEditResult, String> {
        BookManager::delete_pdf_pages(self, id, pages, crops, splits, inserts, order).await
    }

    fn path_prefix(&self) -> PathBuf {
        BookManager::path_prefix(self)
    }

    fn es_manager(&self) -> Arc<dyn EsManagerApi> {
        self.es.clone()
    }

    async fn get_book(&self, id: i64) -> Result<Book, BookLookupError> {
        BookManager::get_book(self, id).await
    }

    async fn get_categories(&self) -> Result<Value, String> {
        BookManager::get_categories(self).await.map(|categories| json!(categories))
    }

    async fn get_books_in_category_paged(&self, category: &str, size: Option<i64>, cursor: Option<&str>) -> Result<BookPage, String> {
        BookManager::get_books_in_category_paged(self, category, size.unwrap_or(DEFAULT_CATEGORY_PAGE_SIZE), cursor.unwrap_or("")).await
    }

    async fn get_book_content(&self, id: i64) -> BookContent {
        BookManager::get_book_content(self, id).await
    }

    async fn get_book_preview(&self, id: i64, chapters: Option<i64>, resource_base_url: Option<&str>) -> BookResponse {
        // 음수와 0은 전체 챕터다.
        let chapters = chapters.map(|n| n.clamp(0, i64::from(u32::MAX)) as u32);
        BookManager::get_book_preview_with_base(self, id, None, chapters, resource_base_url.unwrap_or("")).await
    }

    async fn get_book_preview_with_pages(&self, id: i64, pages: Option<i64>, chapters: Option<i64>, resource_base_url: Option<&str>) -> BookResponse {
        let pages = pages.map(|n| n.clamp(0, i64::from(u32::MAX)) as u32);
        let chapters = chapters.map(|n| n.clamp(0, i64::from(u32::MAX)) as u32);
        BookManager::get_book_preview_with_base(self, id, pages, chapters, resource_base_url.unwrap_or("")).await
    }

    async fn get_pdf_pages(&self, id: i64, start: i64, end: i64) -> BookResponse {
        BookManager::get_pdf_pages(self, id, start, end).await
    }

    async fn get_pdf_page_image(&self, id: i64, page: i64, raster: bool) -> BookResponse {
        BookManager::get_pdf_page_image(self, id, page, raster).await
    }

    async fn get_html_resource(&self, book_id: i64, resource_path: &str) -> BookResponse {
        BookManager::get_html_resource(self, book_id, resource_path).await
    }

    async fn get_cover(&self, book_id: i64, width: Option<i64>) -> BookResponse {
        BookManager::get_cover(self, book_id, width).await
    }

    async fn validate_epub(&self, book_id: i64) -> Result<EpubValidation, String> {
        BookManager::validate_epub(self, book_id).await
    }

    async fn validate_pdf(&self, book_id: i64) -> Result<PdfValidation, String> {
        BookManager::validate_pdf(self, book_id).await
    }

    async fn get_books_in_category(&self, category: &str) -> Result<Vec<Book>, String> {
        BookManager::get_books_in_category(self, category).await
    }

    async fn get_latest_books(&self, size: i64, exclude_categories: Option<&[String]>) -> Result<BookPage, String> {
        BookManager::get_latest_books(self, size, exclude_categories.map(<[String]>::to_vec)).await
    }

    async fn search_by_keyword_paged(&self, keyword: &str, size: i64, offset: i64, excluded: Option<&[String]>, category: Option<&str>) -> Result<BookPage, String> {
        BookManager::search_by_keyword_paged(self, keyword, size, offset, excluded, category).await
    }

    async fn search_similar_books_paged(&self, book_id: i64, size: i64, offset: i64) -> Result<BookPage, String> {
        BookManager::search_similar_books_paged(self, book_id, size, offset).await
    }

    async fn get_latest_comic_covers(&self, size: i64, cursor: &str, exclude_categories: Option<&[String]>) -> Result<CoverPage, String> {
        let opts = CoverPageOpts { category: None, size: size.max(0) as usize, cursor: Some(cursor.to_string()), exclude_categories: exclude_categories.map(<[String]>::to_vec).unwrap_or_default() };
        BookManager::get_latest_comic_covers(self, opts).await
    }

    async fn get_covered_latest_comic_covers(&self, size: i64, cursor: &str, exclude_categories: Option<&[String]>) -> Result<CoverPage, String> {
        let opts = CoverPageOpts { category: None, size: size.max(0) as usize, cursor: Some(cursor.to_string()), exclude_categories: exclude_categories.map(<[String]>::to_vec).unwrap_or_default() };
        BookManager::get_covered_latest_comic_covers(self, opts).await
    }

    async fn get_work_cover(&self, category: &str, exclude_categories: &[String]) -> Result<Option<(Book, String)>, String> {
        BookManager::get_work_cover(self, category, exclude_categories).await
    }

    async fn get_cover_books_paged(&self, category: &str, size: i64, cursor: &str, exclude_categories: Option<&[String]>) -> Result<CoverPage, String> {
        let opts = CoverPageOpts {
            category: Some(category.to_string()),
            size: size.max(0) as usize,
            cursor: Some(cursor.to_string()),
            exclude_categories: exclude_categories.map(<[String]>::to_vec).unwrap_or_default(),
        };
        BookManager::get_cover_books_paged(self, opts).await
    }

    fn get_category_mismatches(&self, force_refresh: bool) -> Result<MismatchSummary, String> {
        self.try_get_category_mismatches(force_refresh)
    }

    fn get_category_mismatch_details(&self, category: &str) -> Result<MismatchDetails, String> {
        self.try_get_category_mismatch_details(category)
    }

    async fn get_uncovered_books_paged(&self, category: &str, size: i64, cursor: &str, exclude_categories: Option<&[String]>) -> Result<CoverPage, String> {
        let opts = CoverPageOpts { category: Some(category.into()), size: size.max(0) as usize, cursor: Some(cursor.into()), exclude_categories: exclude_categories.unwrap_or_default().to_vec() };
        BookManager::get_uncovered_books_paged(self, opts).await
    }

    async fn set_epub_cover(&self, book_id: i64, url: Option<&str>, image_data: Option<&str>) -> Result<CoverSave, String> {
        BookManager::set_epub_cover(self, book_id, url, image_data).await
    }

    async fn edit_epub_images(&self, book_id: i64, crops: &[Value], splits: &[Value], deletes: &[Value], inserts: &[Value]) -> Result<CoverSave, String> {
        BookManager::edit_epub_images(self, book_id, crops, splits, deletes, inserts).await
    }

    async fn remove_epub_cover(&self, book_id: i64) -> Result<CoverSave, String> {
        BookManager::remove_epub_cover(self, book_id).await
    }

    async fn insert_epub_illustration(&self, book_id: i64, before_idref: &str, url: Option<&str>, image_data: Option<&str>) -> Result<CoverSave, String> {
        BookManager::insert_epub_illustration(self, book_id, before_idref, url, image_data).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn update_book(&self, id: i64, category: &str, title: &str, author: &str, path: &Path, file_type: &str, force: bool) -> Result<(), String> {
        BookManager::update_book_with(self, id, category, title, author, path, file_type, force).await
    }
}
