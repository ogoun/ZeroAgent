use za_core::extract::{ExtractError, PdfText, pdf_error_text, render_pdf};

/// m5 ревью задачи 10: пометка обрыва — только у текста, который извлекатель обрезал;
/// текст ровно в предел без обрыва её не получает.
#[test]
fn cut_marker_follows_truncated() {
    let mut t = PdfText {
        pages_total: 3,
        pages: vec![(1, "abcd".to_owned())],
        truncated: false,
    };
    assert_eq!(
        render_pdf(&t, 1, 4).unwrap(),
        "[pdf: 3 pages; showing 1-1]
--- page 1 ---
abcd"
    );
    t.truncated = true;
    assert!(render_pdf(&t, 1, 4).unwrap().ends_with(
        "
[text cut at 4 characters on page 1]"
    ));
}

/// m2 ревью задачи 10: отказ подпроцесса по размеру входа — тот же текст, что у
/// потребителя до разбора, а не «вывод слишком велик».
#[test]
fn input_too_large_text() {
    assert_eq!(
        pdf_error_text(&ExtractError::InputTooLarge),
        "pdf larger than 33554432 bytes"
    );
    assert_eq!(
        pdf_error_text(&ExtractError::TooLarge),
        "pdf: extractor output too large"
    );
}
