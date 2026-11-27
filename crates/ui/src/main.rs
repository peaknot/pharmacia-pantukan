use pharmacia_ui::{InventoryActions, InventoryState, MainWindow};
use slint::ComponentHandle;

fn main() -> Result<(), slint::PlatformError> {
    let ui = MainWindow::new()?;
    let _ = ui.global::<InventoryState>().get_product_count();
    let _ = ui.global::<InventoryActions>();
    ui.run()
}
