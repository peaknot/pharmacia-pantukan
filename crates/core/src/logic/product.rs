use thiserror::Error;

use crate::model::{Category, CategoryKind, Drug, NewProduct, Product};

#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum ProductError {
    #[error("product name cannot be blank")]
    BlankName,
    #[error("product size cannot be blank")]
    BlankSize,
    #[error("medicine brand name cannot be blank")]
    BlankBrandName,
    #[error("medicine strength cannot be blank")]
    BlankStrength,
}

pub fn validate_new_product(mut product: NewProduct) -> Result<NewProduct, ProductError> {
    product.name = trim_required(product.name, ProductError::BlankName)?;
    product.size = trim_optional(product.size, ProductError::BlankSize)?;
    product.category = validate_category(product.category)?;

    Ok(product)
}

pub fn validate_product(product: Product) -> Result<Product, ProductError> {
    let valid = validate_new_product(NewProduct {
        name: product.name,
        size: product.size,
        markup: product.markup,
        price_override: product.price_override,
        category: product.category,
        status: product.status,
    })?;

    Ok(Product {
        id: product.id,
        name: valid.name,
        size: valid.size,
        markup: valid.markup,
        price_override: valid.price_override,
        category: valid.category,
        status: valid.status,
    })
}

fn trim_required(raw: String, err: ProductError) -> Result<String, ProductError> {
    let trimmed = raw.trim();

    if trimmed.is_empty() {
        Err(err)
    } else if trimmed.len() == raw.len() {
        Ok(raw)
    } else {
        Ok(trimmed.to_owned())
    }
}

fn trim_optional(raw: Option<String>, err: ProductError) -> Result<Option<String>, ProductError> {
    raw.map(|s| trim_required(s, err)).transpose()
}

fn validate_category(category: Category) -> Result<Category, ProductError> {
    match category {
        Category::Medicine(drug) => Ok(Category::Medicine(Drug {
            brand_name: trim_optional(drug.brand_name, ProductError::BlankBrandName)?,
            strength: trim_required(drug.strength, ProductError::BlankStrength)?,
        })),
        other => Ok(other),
    }
}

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
    use crate::model::{Drug, MarkupRate, PriceCents, ProductId, ProductStatus};

    fn medicine(brand: Option<&str>, strength: &str) -> Category {
        Category::Medicine(Drug {
            brand_name: brand.map(Into::into),
            strength: strength.into(),
        })
    }

    fn new_product(name: &str, size: Option<&str>, category: Category) -> NewProduct {
        NewProduct {
            name: name.into(),
            size: size.map(Into::into),
            markup: MarkupRate::try_from("30").unwrap(),
            price_override: Some(PriceCents::from_cents(300)),
            category,
            status: ProductStatus::Active,
        }
    }

    #[test]
    fn validate_new_product_trims_medicine_and_retail_fields() {
        let got = validate_new_product(new_product(
            "  Paracetamol ",
            Some(" 10s  "),
            medicine(Some(" Biogesic "), "\t500 mg "),
        ))
        .unwrap();

        assert_eq!(got.name, "Paracetamol");
        assert_eq!(got.size.as_deref(), Some("10s"));
        assert_eq!(got.category, medicine(Some("Biogesic"), "500 mg"));
        assert_eq!(got.markup, MarkupRate::try_from("30").unwrap());
        assert_eq!(got.price_override, Some(PriceCents::from_cents(300)));

        let food = validate_new_product(new_product(" SkyFlakes ", None, Category::Food)).unwrap();
        assert_eq!(food.name, "SkyFlakes");
        assert_eq!(food.category, Category::Food);
    }

    #[test]
    fn validate_new_product_allows_unbranded_medicine_and_no_size() {
        let input = NewProduct {
            price_override: None,
            ..new_product("Ibuprofen", None, medicine(None, "200 mg"))
        };
        assert_eq!(validate_new_product(input.clone()), Ok(input));
    }

    #[test]
    fn validate_new_product_rejects_blank_fields() {
        for blank in ["", " \t\n "] {
            assert_eq!(
                validate_new_product(new_product(blank, None, Category::Misc)),
                Err(ProductError::BlankName)
            );
            assert_eq!(
                validate_new_product(new_product("X", Some(blank), Category::Misc)),
                Err(ProductError::BlankSize)
            );
            assert_eq!(
                validate_new_product(new_product("X", None, medicine(Some(blank), "500 mg"))),
                Err(ProductError::BlankBrandName)
            );
            assert_eq!(
                validate_new_product(new_product("X", None, medicine(None, blank))),
                Err(ProductError::BlankStrength)
            );
        }
    }

    #[test]
    fn validate_product_preserves_id_status_and_rejects_blanks() {
        let product = Product {
            id: ProductId::new(42),
            name: " Cotton Bandage ".into(),
            size: None,
            markup: MarkupRate::try_from("50").unwrap(),
            price_override: None,
            category: Category::Misc,
            status: ProductStatus::Inactive,
        };

        let got = validate_product(product.clone()).unwrap();
        assert_eq!(got.id, ProductId::new(42));
        assert_eq!(got.status, ProductStatus::Inactive);
        assert_eq!(got.name, "Cotton Bandage");
        assert_eq!(got.markup, MarkupRate::try_from("50").unwrap());
        assert_eq!(got.price_override, None);

        let with_override = Product {
            price_override: Some(PriceCents::from_cents(3500)),
            ..product.clone()
        };
        assert_eq!(
            validate_product(with_override).unwrap().price_override,
            Some(PriceCents::from_cents(3500))
        );

        let blank_name = Product {
            name: "  ".into(),
            ..product.clone()
        };
        assert_eq!(validate_product(blank_name), Err(ProductError::BlankName));

        for blank in [" ", ""] {
            let blank_strength = Product {
                category: medicine(None, blank),
                ..product.clone()
            };
            assert_eq!(
                validate_product(blank_strength),
                Err(ProductError::BlankStrength)
            );
        }
    }

    #[test]
    fn category_kind_maps_all_variants() {
        let drug = Drug {
            brand_name: Some("Biogesic".into()),
            strength: "500 mg".into(),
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
