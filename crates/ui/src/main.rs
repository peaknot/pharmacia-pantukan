slint::include_modules!();

fn main() -> Result<(), slint::PlatformError> {
    // Stage 3 only checks that the generated Slint API compiles.
    let _ = std::any::type_name::<pharmacia_core::db::DbError>();
    let _ = (
        BadgeTone::Good,
        ModalKind::None,
        ProductRow::default(),
        BatchRow::default(),
        SelectedProductDetail::default(),
    );

    let ui = MainWindow::new()?;
    let _ = ui.global::<InventoryState>().get_product_count();
    let _ = ui.global::<InventoryActions>();
    ui.run()
}
