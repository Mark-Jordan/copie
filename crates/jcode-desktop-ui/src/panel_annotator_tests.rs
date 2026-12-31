use super::*;

#[gpui::test]
fn panel_sends_the_annotation_through_the_bridge_without_clearing_the_draft(
    cx: &mut gpui::TestAppContext,
) {
    let (bridge, commands) = crate::harness::spawn_recording();
    let (panel, vcx) = cx.add_window_view(|_, cx| {
        let mut panel = Panel::new("annotator-panel".into(), None, None, bridge, cx);
        panel.history_loaded = true;
        panel
    });
    let image = crate::clipboard_image::ClipboardImage {
        media_type: "image/png".into(),
        bytes: include_bytes!("../../../assets/previews/image-preview.png").to_vec(),
        width: 640,
        height: 480,
    };
    let encoded = base64::engine::general_purpose::STANDARD.encode(image.bytes.clone());
    panel.update(vcx, |panel, cx| {
        panel.input.update(cx, |input, cx| {
            input.set_content("draft stays".into(), cx);
            input.attach_image_for_test(image, cx);
            cx.notify();
        });
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel
                .input
                .update(cx, |input, cx| input.open_annotator(0, window, cx));
        });
    });
    vcx.run_until_parked();
    let input_entity = panel.read_with(vcx, |panel, _| panel.input.clone());
    let overall = input_entity
        .read_with(vcx, |input, _| input.annotator_overall_for_test())
        .expect("annotator opened");
    overall.update(vcx, |field, cx| {
        field.set_content("fix the button".into(), cx)
    });
    vcx.update(|window, cx| {
        input_entity.update(cx, |input, cx| input.send_annotation(window, cx));
    });
    vcx.run_until_parked();
    match commands.try_recv() {
        Ok(Command::Send {
            session_id,
            content,
            images,
            ..
        }) => {
            assert_eq!(session_id, "annotator-panel");
            assert_eq!(content, "[图片 1] 用户标注：\n整体说明：fix the button");
            assert_eq!(images, vec![("image/png".to_string(), encoded)]);
        }
        other => panic!("expected a Send command, got {:?}", other.is_ok()),
    }
    panel.read_with(vcx, |panel, cx| {
        assert_eq!(panel.input.read(cx).content.as_ref(), "draft stays");
        assert_eq!(panel.input.read(cx).attachment_count_for_test(), 0);
    });
}
