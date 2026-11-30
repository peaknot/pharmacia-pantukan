use std::cell::RefCell;
use std::rc::Rc;

use pharmacia_core::db::DbError;
use slint::{ComponentHandle, ModelRc, SharedString, VecModel, Weak};

use crate::format::ProductFormValues;
use crate::inventory::InventoryController;
use crate::{BadgeTone, BatchRow, InventoryActions, InventoryState, MainWindow, ModalKind, ProductRow};

struct UiModels {
    products: Rc<VecModel<ProductRow>>,
    batches: Rc<VecModel<BatchRow>>,
}

impl UiModels {
    fn new() -> Self {
        Self {
            products: Rc::new(VecModel::default()),
            batches: Rc::new(VecModel::default()),
        }
    }
}

pub fn bind(ui: &MainWindow, controller: InventoryController) {
    let ctrl = Rc::new(RefCell::new(controller));
    let models = Rc::new(UiModels::new());

    {
        let state = ui.global::<InventoryState>();
        state.set_products(ModelRc::from(models.products.clone()));
        state.set_batches(ModelRc::from(models.batches.clone()));
        sync_ui(ui, &ctrl.borrow(), &models);
    }

    let actions = ui.global::<InventoryActions>();

    {
        let (ui_w, ctrl, models) = (ui.as_weak(), ctrl.clone(), models.clone());
        actions.on_search_edited(move |text| {
            run_query(&ui_w, &ctrl, &models, |c| c.set_query(text.to_string()));
        });
    }

    {
        let (ui_w, ctrl, models) = (ui.as_weak(), ctrl.clone(), models.clone());
        actions.on_clear_filters(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let mut c = ctrl.borrow_mut();
            if let Err(err) = c.clear_filters() {
                show_error_banner(&ui, &err.to_string());
                return;
            }
            let state = ui.global::<InventoryState>();
            state.set_search_query(SharedString::new());
            state.set_category_index(c.category_index());
            state.set_status_index(c.status_index());
            state.set_preset_index(c.preset_index());
            sync_ui(&ui, &c, &models);
        });
    }

    {
        let (ui_w, ctrl, models) = (ui.as_weak(), ctrl.clone(), models.clone());
        actions.on_category_changed(move |idx| {
            run_query(&ui_w, &ctrl, &models, |c| c.set_category_index(idx));
        });
    }

    {
        let (ui_w, ctrl, models) = (ui.as_weak(), ctrl.clone(), models.clone());
        actions.on_status_changed(move |idx| {
            run_query(&ui_w, &ctrl, &models, |c| c.set_status_index(idx));
        });
    }

    {
        let (ui_w, ctrl, models) = (ui.as_weak(), ctrl.clone(), models.clone());
        actions.on_preset_changed(move |idx| {
            run_query(&ui_w, &ctrl, &models, |c| c.set_preset_index(idx));
        });
    }

    {
        let (ui_w, ctrl, models) = (ui.as_weak(), ctrl.clone(), models.clone());
        actions.on_sort_changed(move |idx| {
            run_query(&ui_w, &ctrl, &models, |c| c.set_sort_index(idx));
        });
    }

    {
        let (ui_w, ctrl, models) = (ui.as_weak(), ctrl.clone(), models.clone());
        actions.on_row_selected(move |idx| {
            let Ok(row) = usize::try_from(idx) else {
                return;
            };
            run_query(&ui_w, &ctrl, &models, |c| c.select_row(row));
        });
    }

    {
        let ui_w = ui.as_weak();
        actions.on_open_create_product(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let state = ui.global::<InventoryState>();
            write_product_form(&state, &ProductFormValues {
                category_index: 0,
                name: SharedString::new(),
                brand: SharedString::new(),
                strength: SharedString::new(),
                size: SharedString::new(),
                markup: SharedString::new(),
                price_override: SharedString::new(),
                status_index: 0,
            });
            state.set_form_error(SharedString::new());
            state.set_modal(ModalKind::CreateProduct);
        });
    }

    {
        let (ui_w, ctrl) = (ui.as_weak(), ctrl.clone());
        actions.on_open_edit_product(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let Some(values) = ctrl.borrow().edit_form_for_selected() else {
                return;
            };
            let state = ui.global::<InventoryState>();
            write_product_form(&state, &values);
            state.set_form_error(SharedString::new());
            state.set_modal(ModalKind::EditProduct);
        });
    }

    {
        let (ui_w, ctrl) = (ui.as_weak(), ctrl.clone());
        actions.on_open_receive_batch(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            if !ctrl.borrow().has_selection() {
                return;
            }
            let state = ui.global::<InventoryState>();
            state.set_batch_qty(SharedString::new());
            state.set_batch_total_cost(SharedString::new());
            state.set_batch_expiry(SharedString::new());
            state.set_form_error(SharedString::new());
            state.set_modal(ModalKind::ReceiveBatch);
        });
    }

    {
        let ui_w = ui.as_weak();
        actions.on_close_modal(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let state = ui.global::<InventoryState>();
            state.set_form_error(SharedString::new());
            state.set_modal(ModalKind::None);
        });
    }

    {
        let (ui_w, ctrl, models) = (ui.as_weak(), ctrl.clone(), models.clone());
        actions.on_submit_product_form(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let state = ui.global::<InventoryState>();
            let form = read_product_form(&state);
            let modal = state.get_modal();

            let mut c = ctrl.borrow_mut();
            let result = match modal {
                ModalKind::CreateProduct => c.create_product(&form).map(|p| format!("Added {}", p.name)),
                ModalKind::EditProduct => {
                    c.update_selected_product(&form).map(|p| format!("Saved {}", p.name))
                }
                _ => return,
            };

            match result {
                Ok(msg) => {
                    state.set_modal(ModalKind::None);
                    state.set_form_error(SharedString::new());
                    state.set_banner_tone(BadgeTone::Good);
                    state.set_banner_text(msg.into());
                    sync_ui(&ui, &c, &models);
                }
                Err(err) => {
                    state.set_form_error(err.into());
                }
            }
        });
    }

    {
        let (ui_w, ctrl, models) = (ui.as_weak(), ctrl.clone(), models.clone());
        actions.on_submit_batch_form(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let state = ui.global::<InventoryState>();
            let mut c = ctrl.borrow_mut();

            match c.receive_batch_for_selected(
                &state.get_batch_qty(),
                &state.get_batch_total_cost(),
                &state.get_batch_expiry(),
            ) {
                Ok(batch) => {
                    state.set_modal(ModalKind::None);
                    state.set_form_error(SharedString::new());
                    state.set_banner_tone(BadgeTone::Good);
                    state.set_banner_text(slint::format!(
                        "Received {} units ({}/unit)",
                        batch.qty_received,
                        batch.unit_cost
                    ));
                    sync_ui(&ui, &c, &models);
                }
                Err(err) => {
                    state.set_form_error(err.into());
                }
            }
        });
    }

    {
        let ui_w = ui.as_weak();
        actions.on_dismiss_banner(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            ui.global::<InventoryState>()
                .set_banner_text(SharedString::new());
        });
    }
}

fn run_query(
    ui_w: &Weak<MainWindow>,
    ctrl: &RefCell<InventoryController>,
    models: &UiModels,
    op: impl FnOnce(&mut InventoryController) -> Result<(), DbError>,
) {
    let Some(ui) = ui_w.upgrade() else { return };
    let mut c = ctrl.borrow_mut();
    match op(&mut c) {
        Ok(()) => sync_ui(&ui, &c, models),
        Err(err) => show_error_banner(&ui, &err.to_string()),
    }
}

fn sync_ui(ui: &MainWindow, ctrl: &InventoryController, models: &UiModels) {
    let snap = ctrl.snapshot();
    let count = i32::try_from(snap.products.len()).unwrap_or(i32::MAX);
    models.products.set_vec(snap.products);
    models.batches.set_vec(snap.batches);

    let state = ui.global::<InventoryState>();
    state.set_product_count(count);
    state.set_selected_row(snap.selected_row);
    state.set_detail(snap.detail);
}

fn show_error_banner(ui: &MainWindow, message: &str) {
    let state = ui.global::<InventoryState>();
    state.set_banner_tone(BadgeTone::Danger);
    state.set_banner_text(message.into());
}

fn write_product_form(state: &InventoryState<'_>, values: &ProductFormValues) {
    state.set_form_category_index(values.category_index);
    state.set_form_name(values.name.clone());
    state.set_form_brand(values.brand.clone());
    state.set_form_strength(values.strength.clone());
    state.set_form_size(values.size.clone());
    state.set_form_markup(values.markup.clone());
    state.set_form_price_override(values.price_override.clone());
    state.set_form_status_index(values.status_index);
}

fn read_product_form(state: &InventoryState<'_>) -> ProductFormValues {
    ProductFormValues {
        category_index: state.get_form_category_index(),
        name: state.get_form_name(),
        brand: state.get_form_brand(),
        strength: state.get_form_strength(),
        size: state.get_form_size(),
        markup: state.get_form_markup(),
        price_override: state.get_form_price_override(),
        status_index: state.get_form_status_index(),
    }
}
