use crate::model::{Category, CategoryKind};

pub fn category_kind(category: &Category) -> CategoryKind {
    match category {
        Category::Medicine(_) => CategoryKind::Medicine,
        Category::Cosmetics => CategoryKind::Cosmetics,
        Category::Food => CategoryKind::Food,
        Category::Beverage => CategoryKind::Beverage,
        Category::Misc => CategoryKind::Misc,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Drug;

    #[test]
    fn category_kind_maps_all_variants() {
        let drug = Drug {
            generic_name: "Paracetamol".into(),
            brand_name: Some("Biogesic".into()),
            strength: Some("500 mg".into()),
        };
        assert_eq!(
            category_kind(&Category::Medicine(drug)),
            CategoryKind::Medicine
        );
        assert_eq!(category_kind(&Category::Cosmetics), CategoryKind::Cosmetics);
        assert_eq!(category_kind(&Category::Food), CategoryKind::Food);
        assert_eq!(category_kind(&Category::Beverage), CategoryKind::Beverage);
        assert_eq!(category_kind(&Category::Misc), CategoryKind::Misc);
    }
}
