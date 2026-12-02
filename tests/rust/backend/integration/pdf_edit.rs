#[path = "../common/mod.rs"]
mod common;
use crate::common::pdf_edit_env::env;
use crate::common::shared_fixtures::split;
use base64::Engine;
use book_manager::PdfEditResult;
use common::pdf::widths;
use serde_json::json;
use std::fs;
use std::sync::Arc;

#[tokio::test]
async fn removes_original_page_numbers_and_reindexes_same_id() {
    let e = env();
    let original = fs::read(&e.pdf).unwrap();
    let (result, error) = e.edit(&[2, 4, 2], None).await;
    assert_eq!(error, None);
    assert_eq!(result.unwrap(), PdfEditResult { remaining_pages: 3, backup: "0_trash/book.pdf".into(), backup_created: true, ..PdfEditResult::default() });
    assert_eq!(widths(&e.pdf), [100, 102, 104]);
    assert_eq!(fs::read(e.backup()).unwrap(), original);
    e.es.with(|s| {
        // 같은 ID로 덮어쓴다. 지웠다가 다시 넣지 않는다.
        assert!(s.deleted.is_empty());
        let doc = &s.inserted[0][&1];
        assert_eq!(doc["page_count"], 3);
        assert_eq!(doc["file_size"], fs::metadata(&e.pdf).unwrap().len());
        for (key, value) in [("category", "cat"), ("title", "Title"), ("author", "Author"), ("file_path", "cat/book.pdf"), ("file_type", "pdf")] {
            assert_eq!(doc[key], value);
        }
    });
    e.assert_no_parts();
}

#[tokio::test]
async fn reorder_prefix_preserves_tail_and_uses_original_numbers_for_deletion() {
    let e = env();
    let (result, error) = e.edit(&[2], Some(&[3, 1, 2])).await;
    assert_eq!(error, None);
    assert_eq!(result.unwrap().remaining_pages, 4);
    assert_eq!(widths(&e.pdf), [102, 100, 103, 104]);
}

#[tokio::test]
async fn repeated_edit_never_overwrites_first_backup() {
    let e = env();
    let original = fs::read(&e.pdf).unwrap();
    assert_eq!(e.edit(&[2], None).await.1, None);
    let (result, error) = e.edit(&[2], None).await;
    assert_eq!(error, None);
    assert!(!result.unwrap().backup_created);
    assert_eq!(widths(&e.pdf), [100, 103, 104]);
    assert_eq!(fs::read(e.backup()).unwrap(), original);
}

#[tokio::test]
async fn invalid_edits_leave_file_backup_and_index_untouched() {
    for (pages, order, expected) in [
        (vec![], None, "변경할 쪽을 선택하세요"),
        (vec![0], None, "페이지 범위가 잘못되었습니다 (1~5)"),
        (vec![6], None, "페이지 범위가 잘못되었습니다 (1~5)"),
        (vec![1, 2, 3, 4, 5], None, "모든 페이지를 삭제할 수 없습니다"),
        (vec![], Some(vec![2, 2]), "쪽 순서가 잘못되었습니다"),
        (vec![], Some(vec![1, 3]), "쪽 순서가 잘못되었습니다"),
        (vec![], Some(vec![1, 2, 3, 4, 5, 6]), "쪽 순서가 잘못되었습니다"),
    ] {
        let e = env();
        let original = fs::read(&e.pdf).unwrap();
        let (result, error) = e.edit(&pages, order.as_deref()).await;
        assert_eq!(result, None);
        assert_eq!(error.as_deref(), Some(expected));
        assert_eq!(fs::read(&e.pdf).unwrap(), original);
        assert!(!e.backup().exists());
        e.es.with(|s| {
            assert!(s.deleted.is_empty());
            assert!(s.inserted.is_empty());
        });
        e.assert_no_parts();
    }
}

/// 문서 번호가 inode라서 편집 뒤에도 같은 파일(inode)이어야 한다.
#[tokio::test]
async fn edit_keeps_inode_so_document_id_still_matches_file() {
    use std::os::unix::fs::MetadataExt;
    let e = env();
    let before = fs::metadata(&e.pdf).unwrap().ino();
    assert_eq!(e.edit(&[2], None).await.1, None);
    assert_eq!(fs::metadata(&e.pdf).unwrap().ino(), before);
    assert_eq!(widths(&e.pdf), [100, 102, 103, 104]);
    e.assert_no_parts();
}

/// 덮어쓰기 도중 실패해 원본이 일부만 남은 상황을 흉내 낸다. `fails`번째 쓰기까지 실패한다.
fn fail_writes_to_pdf(e: &crate::common::pdf_edit_env::Env, fails: usize) {
    let path = e.pdf.clone();
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    e.fs.set_write(move |p| {
        if p != path || count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= fails {
            return None;
        }
        fs::write(p, b"partial").unwrap();
        Some(std::io::Error::other("replace failed"))
    });
}

#[tokio::test]
async fn replace_failure_restores_original_and_keeps_backup_and_cleans_parts() {
    use std::os::unix::fs::MetadataExt;
    let e = env();
    let original = fs::read(&e.pdf).unwrap();
    let inode = fs::metadata(&e.pdf).unwrap().ino();
    fail_writes_to_pdf(&e, 1);
    let (result, error) = e.edit(&[2], None).await;
    assert_eq!(result, None);
    assert!(error.unwrap().contains("replace failed"));
    assert_eq!(fs::read(&e.pdf).unwrap(), original);
    assert_eq!(fs::metadata(&e.pdf).unwrap().ino(), inode);
    assert_eq!(fs::read(e.backup()).unwrap(), original);
    e.es.with(|s| assert!(s.deleted.is_empty()));
    e.assert_no_parts();
}

#[tokio::test]
async fn replace_failure_after_earlier_backup_restores_current_content() {
    let e = env();
    let first = fs::read(&e.pdf).unwrap();
    assert_eq!(e.edit(&[2], None).await.1, None);
    let current = fs::read(&e.pdf).unwrap();
    fail_writes_to_pdf(&e, 1);
    let (_, error) = e.edit(&[2], None).await;
    assert!(error.unwrap().contains("replace failed"));
    assert_eq!(fs::read(&e.pdf).unwrap(), current);
    assert_eq!(fs::read(e.backup()).unwrap(), first);
    e.assert_no_parts();
}

#[tokio::test]
async fn sync_failure_restores_original() {
    let e = env();
    let original = fs::read(&e.pdf).unwrap();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    // 편집 전 사본(1번째)과 휴지통 백업(2번째) sync는 통과하고 덮어쓴 원본 sync(3번째)만 실패한다.
    e.fs.set_sync_file(move |_| (calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 2).then(|| std::io::Error::other("sync failed")));
    let (_, error) = e.edit(&[2], None).await;
    assert!(error.unwrap().contains("sync failed"));
    assert_eq!(fs::read(&e.pdf).unwrap(), original);
    e.assert_no_parts();
}

#[tokio::test]
async fn restore_failure_keeps_safety_copy_and_names_it() {
    let e = env();
    assert_eq!(e.edit(&[2], None).await.1, None);
    let current = fs::read(&e.pdf).unwrap();
    fail_writes_to_pdf(&e, 2);
    let (_, error) = e.edit(&[2], None).await;
    let error = error.unwrap();
    assert!(error.contains("replace failed"), "{error}");
    let kept: Vec<_> = fs::read_dir(e.pdf.parent().unwrap()).unwrap().flatten().map(|d| d.path()).filter(|p| p.to_string_lossy().ends_with(".part")).collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert!(error.contains(&*kept[0].to_string_lossy()), "{error}");
    assert_eq!(fs::read(&kept[0]).unwrap(), current);
}

#[tokio::test]
async fn reindex_failure_reports_backup_and_invalidates_only_this_cover() {
    let e = env();
    let cache = e.root.path().join(".cover_cache");
    fs::create_dir_all(&cache).unwrap();
    for name in ["1.v1.jpg", "1.v2.jpg", "2.v1.jpg"] {
        fs::write(cache.join(name), b"old").unwrap();
    }
    let previews = e.root.path().join(".preview_cache");
    fs::create_dir_all(&previews).unwrap();
    for name in ["1.pdf", "1_p1-2.pdf", "2.pdf", "2_p1-2.pdf"] {
        fs::write(previews.join(name), b"old").unwrap();
    }
    e.es.fail("insert", "offline");
    let (result, error) = e.edit(&[2], None).await;
    assert_eq!(result, None);
    let error = error.unwrap();
    assert!(error.contains("색인 갱신에 실패했습니다"), "{error}");
    assert!(error.contains("0_trash/book.pdf"));
    assert!(error.contains("offline"));
    assert_eq!(widths(&e.pdf), [100, 102, 103, 104]);
    assert!(!cache.join("1.v1.jpg").exists());
    assert!(!cache.join("1.v2.jpg").exists());
    assert!(cache.join("2.v1.jpg").exists());
    assert!(!previews.join("1.pdf").exists());
    assert!(!previews.join("1_p1-2.pdf").exists());
    assert!(previews.join("2.pdf").exists());
    assert!(previews.join("2_p1-2.pdf").exists());
}

#[tokio::test]
async fn reorder_keeps_metadata_and_inherited_page_attributes() {
    let e = env();
    let mut pdf = lopdf::Document::load(&e.pdf).unwrap();
    let info = pdf.add_object(lopdf::dictionary! {"Title" => lopdf::Object::string_literal("Example")});
    pdf.trailer.set("Info", info);
    let first = pdf.get_pages()[&1];
    let parent = pdf.get_object(first).unwrap().as_dict().unwrap().get(b"Parent").unwrap().as_reference().unwrap();
    pdf.get_object_mut(parent).unwrap().as_dict_mut().unwrap().set("Rotate", 90);
    pdf.get_object_mut(parent).unwrap().as_dict_mut().unwrap().set("CropBox", vec![0.into(), 0.into(), 50.into(), 60.into()]);
    pdf.save(&e.pdf).unwrap();
    assert_eq!(e.edit(&[], Some(&[2, 1])).await.1, None);
    let pdf = lopdf::Document::load(&e.pdf).unwrap();
    assert_eq!(pdf.get_dictionary(info).unwrap().get(b"Title").unwrap().as_str().unwrap(), b"Example");
    for id in pdf.get_pages().values() {
        let page = pdf.get_dictionary(*id).unwrap();
        assert_eq!(page.get(b"Rotate").unwrap().as_i64().unwrap(), 90);
        assert_eq!(page.get(b"CropBox").unwrap().as_array().unwrap().len(), 4);
    }
}

#[tokio::test]
async fn crop_removes_pixels_and_resizes_only_selected_page() {
    let e = env();
    let img = image::RgbImage::from_fn(100, 60, |x, y| image::Rgb([x as u8, y as u8, 0]));
    common::pdf::write_image_pdf(&e.pdf, &[img.clone(), img]);
    let crops = [json!({"page":1,"x0":0.2,"y0":0.1,"x1":0.8,"y1":0.9})];
    let result = e.bm.delete_pdf_pages(1, &[], Some(&crops), None, None, None).await.unwrap();
    assert_eq!(result.cropped_pages, 1);
    assert_eq!(common::pdf::mediabox_size(&e.pdf, 1), (60.0, 48.0));
    assert_eq!(common::pdf::mediabox_size(&e.pdf, 2), (100.0, 60.0));
    let doc = common::pdf::load(&e.pdf);
    let stream = common::pdf::first_xobject(&doc, 1);
    let data = stream.get_plain_content().unwrap();
    assert_eq!(&data[..3], &[20, 6, 0]);
    assert_eq!(data.len(), 60 * 48 * 3);
    let second = common::pdf::first_xobject(&doc, 2).get_plain_content().unwrap();
    assert_eq!(&second[..3], &[0, 0, 0]);
}

#[tokio::test]
async fn split_keeps_both_halves_together_when_reordered() {
    let e = env();
    let img = image::RgbImage::from_fn(100, 60, |x, y| image::Rgb([x as u8, y as u8, 0]));
    common::pdf::write_image_pdf(&e.pdf, &[img.clone(), img]);
    let splits = [json!({"page":1,"first":{"x0":0.0,"y0":0.0,"x1":0.4,"y1":1.0},"second":{"x0":0.4,"y0":0.0,"x1":1.0,"y1":1.0}})];
    let result = e.bm.delete_pdf_pages(1, &[], None, Some(&splits), None, Some(&[2, 1])).await.unwrap();
    assert_eq!(result.split_pages, 1);
    assert_eq!(widths(&e.pdf), [100, 40, 60]);
    let doc = common::pdf::load(&e.pdf);
    assert_eq!(&common::pdf::first_xobject(&doc, 3).get_plain_content().unwrap()[..3], &[40, 0, 0]);
}

#[tokio::test]
async fn inserted_page_survives_removal_of_its_reference_page() {
    let e = env();
    let image = common::image::png_solid(80, 160, [10, 20, 30]);
    let inserts = [json!({"page":2,"image_data":base64::engine::general_purpose::STANDARD.encode(image)})];
    let result = e.bm.delete_pdf_pages(1, &[2], None, None, Some(&inserts), Some(&[2, 1])).await.unwrap();
    assert_eq!(result.remaining_pages, 5);
    assert_eq!(result.inserted_pages, 1);
    assert_eq!(widths(&e.pdf), [101, 100, 102, 103, 104]);
    assert_eq!(common::pdf::mediabox_size(&e.pdf, 1), (101.0, 202.0));
}

#[tokio::test]
async fn unsupported_crop_and_bad_image_preserve_original_before_backup() {
    for (crops, inserts, expected) in [
        (Some(vec![json!({"page":1,"x0":0.0,"y0":0.0,"x1":1.0,"y1":1.0})]), None, "크롭할 수 없습니다"),
        (None, Some(vec![json!({"page":1,"image_data":"@@@@"})]), "이미지 데이터를 읽을 수 없습니다"),
        (None, Some(vec![json!({"page":1,"image_data":"YWJj"})]), "이미지 형식을 읽을 수 없습니다"),
    ] {
        let e = env();
        let original = fs::read(&e.pdf).unwrap();
        let (result, error) = split(e.bm.delete_pdf_pages(1, &[], crops.as_deref(), None, inserts.as_deref(), None).await);
        assert_eq!(result, None);
        assert!(error.as_deref().unwrap_or("").contains(expected), "{error:?}");
        assert_eq!(fs::read(&e.pdf).unwrap(), original);
        assert!(!e.backup().exists());
        e.assert_no_parts();
    }
}

#[tokio::test]
async fn http_validates_edit_shapes_before_opening_pdf() {
    use auth_manager::auth_service::Claims;
    use backend::api_router::{AppDeps, AuthMode, app_with};
    let e = env();
    let original = fs::read(&e.pdf).unwrap();
    let client = common::TestClient::with_app(app_with(AppDeps::new(AuthMode::Fixed(Claims::with_role("admin"))).with_book_manager(Arc::new(e.bm))));
    for body in [
        json!({"pages":"1"}),
        json!({"crops":[{"page":1,"x0":0.0}]}),
        json!({"splits":[{"page":1}]}),
        json!({"inserts":[{"page":1}]}),
        json!({"inserts":[{"page":1,"url":"https://example.com/x","image_data":"AAAA"}]}),
    ] {
        let response = client.post_json("/pdf-pages/1/delete", &body).await;
        assert_eq!(response.status, 422, "{body}: {}", response.text());
    }
    assert_eq!(client.post_json("/pdf-pages/no-id/delete", &json!({})).await.status, 422);
    assert_eq!(fs::read(&e.pdf).unwrap(), original);
}

#[tokio::test]
async fn crop_preserves_lossless_pixels_and_one_bit_row_padding() {
    for kind in ["rgb", "rgb_png", "gray", "bw", "palette"] {
        let e = env();
        common::pdf::make_pixel_pdf(&e.pdf, &[kind]);
        let crops = [json!({"page":1,"x0":0.25,"y0":0.0,"x1":0.75,"y1":1.0})];
        let (_, error) = split(e.bm.delete_pdf_pages(1, &[], Some(&crops), None, None, None).await);
        assert_eq!(error, None, "{kind}");
        let (actual, info) = common::pdf::pixel_image(&e.pdf, 1);
        let expected = common::pdf::flate_source(kind).crop(25, 0, 75, 60);
        assert_eq!(actual.rgb, expected.rgb, "{kind}");
        assert_eq!(info.bpc, if kind == "bw" { 1 } else { 8 });
        assert_eq!(info.filter, "/FlateDecode");
    }
}

#[tokio::test]
async fn crop_keeps_matching_icc_profile() {
    let e = env();
    common::pdf::make_pixel_pdf(&e.pdf, &["rgb"]);
    common::pdf::edit_pdf(&e.pdf, |pdf| {
        let icc = pdf.add_object(lopdf::Stream::new(lopdf::dictionary! {"N"=>3}, common::pdf::srgb_profile()));
        common::pdf::first_xobject_mut(pdf, 1).dict.set("ColorSpace", vec![lopdf::Object::Name(b"ICCBased".to_vec()), icc.into()]);
    });
    let crops = [json!({"page":1,"x0":0.5,"y0":0.0,"x1":1.0,"y1":1.0})];
    e.bm.delete_pdf_pages(1, &[], Some(&crops), None, None, None).await.unwrap();
    let pdf = common::pdf::load(&e.pdf);
    let image = common::pdf::first_xobject(&pdf, 1);
    let space = image.dict.get(b"ColorSpace").unwrap().as_array().unwrap();
    assert_eq!(space[0].as_name().unwrap(), b"ICCBased");
    let profile = pdf.get_object(space[1].as_reference().unwrap()).unwrap().as_stream().unwrap();
    assert_eq!(profile.content, common::pdf::srgb_profile());
}

#[tokio::test]
async fn upload_preview_applies_exif_and_reuses_already_normalized_jpeg() {
    let e = env();
    for orientation in 1..=8 {
        let source = common::image::jpeg_with_orientation(orientation, 200, 100);
        let jpeg = e.bm.preview_insert_upload(&source).await.unwrap();
        assert_eq!(common::image::image_size(&jpeg), if orientation <= 4 { (200, 100) } else { (100, 200) });
        assert_eq!(e.bm.preview_insert_upload(&jpeg).await, Ok(jpeg));
    }
    for data in [b"".as_slice(), b"not an image"] {
        let (jpeg, error) = split(e.bm.preview_insert_upload(data).await);
        assert!(jpeg.is_none());
        assert!(error.is_some());
    }
}

#[tokio::test]
async fn raw_uncompressed_image_can_be_cropped() {
    let e = env();
    common::pdf::make_pixel_pdf(&e.pdf, &["rgb"]);
    common::pdf::edit_pdf(&e.pdf, |pdf| {
        let image = common::pdf::first_xobject_mut(pdf, 1);
        image.content = image.get_plain_content().unwrap();
        image.dict.remove(b"Filter");
        image.dict.remove(b"DecodeParms");
    });
    let crops = [json!({"page":1,"x0":0.5,"y0":0.0,"x1":1.0,"y1":1.0})];
    e.bm.delete_pdf_pages(1, &[], Some(&crops), None, None, None).await.unwrap();
    assert_eq!(common::pdf::pixel_image(&e.pdf, 1).0.pixel(10, 10), [0, 0, 255]);
}

#[tokio::test]
async fn conflicting_or_duplicate_edits_do_not_save() {
    let e = env();
    let original = fs::read(&e.pdf).unwrap();
    let crop = json!({"page":1,"x0":0.0,"y0":0.0,"x1":1.0,"y1":1.0});
    let crops = [crop.clone()];
    let splits = [json!({"page":1,"first":crop,"second":crop})];
    for (pages, crops, splits, expected) in [
        (vec![1], Some(crops.to_vec()), None, "같은 쪽"),
        (vec![1], None, Some(splits.to_vec()), "같은 쪽"),
        (vec![], Some(crops.to_vec()), Some(splits.to_vec()), "같은 쪽"),
        (vec![], Some(vec![crop.clone(), crop]), None, "둘 이상"),
    ] {
        let (result, error) = split(e.bm.delete_pdf_pages(1, &pages, crops.as_deref(), splits.as_deref(), None, None).await);
        assert_eq!(result, None);
        assert!(error.unwrap().contains(expected));
    }
    assert_eq!(fs::read(&e.pdf).unwrap(), original);
    assert!(!e.backup().exists());
}

/// JPEG 헤더의 DQT와 SOF를 읽는다. 엔트로피 데이터는 첫 SOS에서 멈춘다.
fn jpeg_header_segments(bytes: &[u8]) -> Vec<(u8, Vec<u8>)> {
    assert_eq!(&bytes[..2], &[0xff, 0xd8]);
    let mut pos = 2;
    let mut result = Vec::new();
    loop {
        assert_eq!(bytes[pos], 0xff);
        let marker = bytes[pos + 1];
        if marker == 0xda {
            break;
        }
        let len = u16::from_be_bytes([bytes[pos + 2], bytes[pos + 3]]) as usize;
        if [0xdb, 0xc0, 0xc1, 0xc2].contains(&marker) {
            result.push((marker, bytes[pos + 4..pos + 2 + len].to_vec()));
        }
        pos += 2 + len;
    }
    result
}

#[tokio::test]
async fn jpeg_crop_preserves_quantization_sampling_progressive_and_grayscale() {
    use jpeg_encoder::{ColorType, Encoder, QuantizationTableType, SamplingFactor};
    for (gray, progressive, sampling) in
        [(false, false, SamplingFactor::F_1_1), (false, false, SamplingFactor::F_2_1), (false, true, SamplingFactor::F_2_2), (true, false, SamplingFactor::F_1_1), (true, true, SamplingFactor::F_1_1)]
    {
        let e = env();
        let source = image::RgbImage::from_fn(100, 60, |x, _| if x < 50 { image::Rgb([180, 180, 180]) } else { image::Rgb([40, 40, 40]) });
        let pixels = if gray { image::DynamicImage::ImageRgb8(source.clone()).to_luma8().into_raw() } else { source.into_raw() };
        let mut jpeg = Vec::new();
        let mut encoder = Encoder::new(&mut jpeg, 75);
        encoder.set_progressive(progressive);
        encoder.set_sampling_factor(sampling);
        encoder
            .set_quantization_tables(QuantizationTableType::Custom(Box::new(std::array::from_fn(|i| 7 + i as u16))), QuantizationTableType::Custom(Box::new(std::array::from_fn(|i| 90 - i as u16))));
        encoder.encode(&pixels, 100, 60, if gray { ColorType::Luma } else { ColorType::Rgb }).unwrap();
        let expected = jpeg_header_segments(&jpeg);
        common::pdf::make_pixel_pdf(&e.pdf, &["jpeg"]);
        common::pdf::edit_pdf(&e.pdf, |pdf| {
            let stream = common::pdf::first_xobject_mut(pdf, 1);
            stream.content = jpeg.clone();
            stream.dict.set("ColorSpace", if gray { "DeviceGray" } else { "DeviceRGB" });
        });
        let crops = [json!({"page":1,"x0":0.5,"y0":0.0,"x1":1.0,"y1":1.0})];
        e.bm.delete_pdf_pages(1, &[], Some(&crops), None, None, None).await.unwrap();
        let doc = common::pdf::load(&e.pdf);
        let stream = common::pdf::first_xobject(&doc, 1);
        assert_eq!(stream.dict.get(b"Filter").unwrap().as_name().unwrap(), b"DCTDecode");
        let actual = jpeg_header_segments(&stream.content);
        assert_eq!(actual.iter().filter(|(m, _)| *m == 0xdb).collect::<Vec<_>>(), expected.iter().filter(|(m, _)| *m == 0xdb).collect::<Vec<_>>());
        let actual_frame = actual.iter().find(|(m, _)| *m != 0xdb).unwrap();
        let expected_frame = expected.iter().find(|(m, _)| *m != 0xdb).unwrap();
        assert_eq!(actual_frame.0, expected_frame.0);
        assert_eq!(&actual_frame.1[5..], &expected_frame.1[5..]);
        let decoded = image::load_from_memory(&stream.content).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (50, 60));
        assert!(decoded.to_luma8().get_pixel(25, 30)[0] < 50);
        assert_eq!(stream.dict.get(b"ColorSpace").unwrap().as_name().unwrap(), if gray { b"DeviceGray".as_slice() } else { b"DeviceRGB".as_slice() });
    }
}

mod http_contract {
    use super::common;
    use super::common::pdf::widths;
    use crate::common::pdf_edit_env::env;
    use crate::common::shared_fixtures::FetchImage;
    use book_manager::{BookManager, BookManagerDeps};
    use serde_json::json;
    use std::fs;
    use std::sync::Arc;

    #[tokio::test]
    async fn http_edits_books_and_comics_with_the_response_contract() {
        use auth_manager::auth_service::Claims;
        use backend::api_router::{AppDeps, AuthMode, app_with};
        for prefix in ["", "/comics"] {
            let e = env();
            let mut deps = AppDeps::new(AuthMode::Fixed(Claims::with_role("admin")));
            if prefix.is_empty() {
                deps = deps.with_book_manager(Arc::new(e.bm));
            } else {
                deps = deps.with_comics_manager(Arc::new(book_manager::comics_manager::ComicsManager::with_deps(BookManagerDeps::new(e.root.path().to_path_buf(), e.es.clone()))));
            }
            let client = common::TestClient::with_app(app_with(deps));
            let response = client.post_json(&format!("{prefix}/pdf-pages/1/delete"), &json!({"pages":[2,4]})).await;
            assert_eq!(response.status, 200, "{}", response.text());
            assert_eq!(response.json()["status"], "success");
            assert_eq!(response.json()["result"]["remaining_pages"], 3);
            assert_eq!(widths(&e.pdf), [100, 102, 104]);
            let response = client.post_json(&format!("{prefix}/pdf-pages/1/delete"), &json!({"pages":[99]})).await;
            assert_eq!(response.status, 200);
            assert_eq!(response.json()["status"], "failure");
        }
    }

    #[tokio::test]
    async fn http_rejects_non_admin_before_editing_or_body_validation() {
        use backend::api_router::{AppDeps, AuthMode, app_with};
        for prefix in ["", "/comics"] {
            for viewer in [false, true] {
                let e = env();
                let original = fs::read(&e.pdf).unwrap();
                let bm = Arc::new(e.bm);
                let mut client = common::TestClient::with_app(app_with(AppDeps::new(AuthMode::Cookies).with_book_manager(bm.clone()).with_comics_manager(bm)));
                if viewer {
                    let jwt = auth_manager::auth_service::create_jwt_token("viewer@test.com", "viewer", None, None);
                    client = client.cookie("tm_access_token", &jwt);
                }
                let response = client.post_json(&format!("{prefix}/pdf-pages/1/delete"), &json!({"pages":"invalid"})).await;
                assert_eq!(response.status, if viewer { 403 } else { 401 }, "{}", response.text());
                assert_eq!(fs::read(&e.pdf).unwrap(), original);
            }
        }
    }

    #[tokio::test]
    async fn http_url_preview_returns_uncached_jpeg() {
        use auth_manager::auth_service::Claims;
        use backend::api_router::{AppDeps, AuthMode, app_with};
        let e = env();
        let bm = Arc::new(BookManager::with_deps(BookManagerDeps::new(e.root.path().to_path_buf(), e.es.clone()).with_image_fetcher(Arc::new(FetchImage(Ok(common::image::png_solid(
            80,
            160,
            [10, 20, 30],
        )))))));
        let client = common::TestClient::with_app(app_with(AppDeps::new(AuthMode::Fixed(Claims::with_role("admin"))).with_book_manager(bm.clone()).with_comics_manager(bm)));
        for prefix in ["", "/comics"] {
            let path = format!("{prefix}/pdf-pages/1/insert-preview");
            let response = client.post_json(&path, &json!({"url":"https://example.com/image.png"})).await;
            assert_eq!(response.status, 200, "{}", response.text());
            assert_eq!(response.header("content-type"), Some("image/jpeg"));
            assert_eq!(response.header("cache-control"), Some("private, no-store"));
            assert_eq!(common::image::image_size(&response.body), (80, 160));
            assert_eq!(client.post_json(&path, &json!({"url":""})).await.status, 422);
            assert_eq!(client.post_json(&path, &json!({"url":"  "})).await.status, 400);
        }
    }
}
