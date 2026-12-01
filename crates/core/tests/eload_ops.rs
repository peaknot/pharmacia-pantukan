use chrono::{TimeZone, Utc};
use pharmacia_core::db::open_in_memory;
use pharmacia_core::db::operations::eload::{
    ELoadOpError, create_promo, get_markup, get_promo, list_markups, list_promos, set_markup,
    update_promo,
};
use pharmacia_core::db::operations::sale::{add_load, create_sale};
use pharmacia_core::logic::eload::ELoadError;
use pharmacia_core::model::{
    LoadBrand, LoadKind, MarkupRate, Network, NetworkMarkup, NewELoadLine, NewPromo, PhoneNumber,
    PriceCents, ProductStatus, Promo, PromoFilter, PromoId,
};

fn cents(s: &str) -> PriceCents {
    PriceCents::try_from(s).unwrap()
}

fn pct(s: &str) -> MarkupRate {
    MarkupRate::try_from(s).unwrap()
}

#[test]
fn create_get_and_update_promo_round_trips_and_trims() {
    let mut conn = open_in_memory().unwrap();
    assert_eq!(get_promo(&conn, PromoId(999)).unwrap(), None);

    let created = create_promo(
        &mut conn,
        NewPromo {
            brand: LoadBrand::Globe,
            code: "  GO50 ".into(),
            description: Some(" 5GB all-access, 3 days ".into()),
            load_amount: cents("50.00"),
            price: cents("53.00"),
            status: ProductStatus::Active,
        },
    )
    .unwrap();

    assert_eq!(created.brand, LoadBrand::Globe);
    assert_eq!(created.code, "GO50");
    assert_eq!(created.description.as_deref(), Some("5GB all-access, 3 days"));
    assert_eq!(created.load_amount, cents("50.00"));
    assert_eq!(created.price, cents("53.00"));
    assert_eq!(created.status, ProductStatus::Active);
    assert_eq!(get_promo(&conn, created.id).unwrap(), Some(created.clone()));

    let updated = update_promo(
        &mut conn,
        Promo {
            id: created.id,
            brand: LoadBrand::Tm,
            code: " EZ50 ".into(),
            description: None,
            load_amount: cents("50.00"),
            price: cents("52.00"),
            status: ProductStatus::Inactive,
        },
    )
    .unwrap();

    assert_eq!(updated.id, created.id);
    assert_eq!(updated.brand, LoadBrand::Tm);
    assert_eq!(updated.code, "EZ50");
    assert_eq!(updated.description, None);
    assert_eq!(updated.price, cents("52.00"));
    assert_eq!(updated.status, ProductStatus::Inactive);
    assert_eq!(get_promo(&conn, created.id).unwrap(), Some(updated));
}

#[test]
fn list_promos_filters_by_brand_status_and_escaped_query_and_orders() {
    let mut conn = open_in_memory().unwrap();

    let smart_giga = create_promo(
        &mut conn,
        NewPromo {
            brand: LoadBrand::Smart,
            code: "giga50".into(),
            description: Some("2GB + 100% unli texts".into()),
            load_amount: cents("50.00"),
            price: cents("53.00"),
            status: ProductStatus::Active,
        },
    )
    .unwrap();
    let smart_alldata = create_promo(
        &mut conn,
        NewPromo {
            brand: LoadBrand::Smart,
            code: "ALLDATA_50".into(),
            description: Some("2GB shareable".into()),
            load_amount: cents("50.00"),
            price: cents("53.00"),
            status: ProductStatus::Active,
        },
    )
    .unwrap();
    let globe_go = create_promo(
        &mut conn,
        NewPromo {
            brand: LoadBrand::Globe,
            code: "GO50".into(),
            description: Some("5GB all-access".into()),
            load_amount: cents("50.00"),
            price: cents("53.00"),
            status: ProductStatus::Active,
        },
    )
    .unwrap();
    let globe_old = create_promo(
        &mut conn,
        NewPromo {
            brand: LoadBrand::Globe,
            code: "GO90_OLD".into(),
            description: Some("Retired promo".into()),
            load_amount: cents("90.00"),
            price: cents("93.00"),
            status: ProductStatus::Inactive,
        },
    )
    .unwrap();

    // Default filter: Active only, ordered by brand ASC ('globe' < 'smart'), code NOCASE ASC
    let active = list_promos(&conn, &PromoFilter::default()).unwrap();
    let ids: Vec<PromoId> = active.iter().map(|p| p.id).collect();
    assert_eq!(ids, vec![globe_go.id, smart_alldata.id, smart_giga.id]);

    // Filter by brand
    let smart_only = list_promos(
        &conn,
        &PromoFilter {
            brand: Some(LoadBrand::Smart),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        smart_only.iter().map(|p| p.id).collect::<Vec<_>>(),
        vec![smart_alldata.id, smart_giga.id]
    );

    // Filter by Inactive status
    let inactive = list_promos(
        &conn,
        &PromoFilter {
            status: Some(ProductStatus::Inactive),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(inactive, vec![globe_old.clone()]);

    // Escaped wildcard search across code + description ('100%' and '_50')
    let pct_hit = list_promos(
        &conn,
        &PromoFilter {
            query: Some("100%".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(pct_hit, vec![smart_giga]);

    let underscore_hit = list_promos(
        &conn,
        &PromoFilter {
            query: Some("ALLDATA_50".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(underscore_hit, vec![smart_alldata]);
}

#[test]
fn promo_ops_reject_duplicate_brand_code_missing_id_and_invalid_fields() {
    let mut conn = open_in_memory().unwrap();

    let first = create_promo(
        &mut conn,
        NewPromo {
            brand: LoadBrand::Smart,
            code: "GIGA50".into(),
            description: None,
            load_amount: cents("50.00"),
            price: cents("52.00"),
            status: ProductStatus::Active,
        },
    )
    .unwrap();

    // Same code under a different brand succeeds.
    let tnt_same_code = create_promo(
        &mut conn,
        NewPromo {
            brand: LoadBrand::Tnt,
            code: "GIGA50".into(),
            description: None,
            load_amount: cents("50.00"),
            price: cents("52.00"),
            status: ProductStatus::Active,
        },
    )
    .unwrap();

    // Duplicate (brand, code) on create returns DuplicatePromoCode.
    let dup_create = create_promo(
        &mut conn,
        NewPromo {
            brand: LoadBrand::Smart,
            code: " GIGA50 ".into(),
            description: None,
            load_amount: cents("50.00"),
            price: cents("55.00"),
            status: ProductStatus::Active,
        },
    )
    .unwrap_err();
    assert!(matches!(
        dup_create,
        ELoadOpError::DuplicatePromoCode {
            brand: LoadBrand::Smart,
            ref code,
        } if code == "GIGA50"
    ));

    // Duplicate (brand, code) on update returns DuplicatePromoCode without modifying row.
    let dup_update = update_promo(
        &mut conn,
        Promo {
            brand: LoadBrand::Smart,
            ..tnt_same_code.clone()
        },
    )
    .unwrap_err();
    assert!(matches!(
        dup_update,
        ELoadOpError::DuplicatePromoCode {
            brand: LoadBrand::Smart,
            ref code,
        } if code == "GIGA50"
    ));
    assert_eq!(get_promo(&conn, tnt_same_code.id).unwrap(), Some(tnt_same_code));

    // Missing ID on update returns PromoNotFound.
    let missing = update_promo(
        &mut conn,
        Promo {
            id: PromoId(9999),
            ..first.clone()
        },
    )
    .unwrap_err();
    assert!(matches!(missing, ELoadOpError::PromoNotFound(PromoId(9999))));

    // Validation errors surface before DB writes.
    let bad_price = create_promo(
        &mut conn,
        NewPromo {
            brand: LoadBrand::Globe,
            code: "BAD10".into(),
            description: None,
            load_amount: cents("50.00"),
            price: cents("45.00"),
            status: ProductStatus::Active,
        },
    )
    .unwrap_err();
    assert!(matches!(
        bad_price,
        ELoadOpError::ELoad(ELoadError::PriceBelowLoadAmount { .. })
    ));
}

#[test]
fn markup_ops_default_to_zero_update_validate_bounds_and_price_regular_sale_loads() {
    let mut conn = open_in_memory().unwrap();

    assert_eq!(get_markup(&conn, Network::Smart).unwrap(), MarkupRate::ZERO);
    assert_eq!(get_markup(&conn, Network::Globe).unwrap(), MarkupRate::ZERO);
    assert_eq!(
        list_markups(&conn).unwrap(),
        vec![
            NetworkMarkup {
                network: Network::Globe,
                markup: MarkupRate::ZERO,
            },
            NetworkMarkup {
                network: Network::Smart,
                markup: MarkupRate::ZERO,
            },
        ]
    );

    assert_eq!(
        set_markup(&mut conn, Network::Smart, pct("4")).unwrap(),
        pct("4")
    );
    assert_eq!(
        set_markup(&mut conn, Network::Globe, pct("2")).unwrap(),
        pct("2")
    );
    assert_eq!(get_markup(&conn, Network::Smart).unwrap(), pct("4"));
    assert_eq!(
        list_markups(&conn).unwrap(),
        vec![
            NetworkMarkup {
                network: Network::Globe,
                markup: pct("2"),
            },
            NetworkMarkup {
                network: Network::Smart,
                markup: pct("4"),
            },
        ]
    );

    // Rejects > 100% markup (even though MarkupRate supports up to 1000% for products)
    let over = set_markup(&mut conn, Network::Smart, pct("100.01")).unwrap_err();
    assert!(matches!(
        over,
        ELoadOpError::ELoad(ELoadError::MarkupOutOfRange(_))
    ));
    assert_eq!(get_markup(&conn, Network::Smart).unwrap(), pct("4"));

    // Feeds regular e-load pricing in sale::add_load (TNT uses Smart 4%: ₱50 -> ₱52.00)
    let now = Utc.with_ymd_and_hms(2026, 11, 30, 10, 0, 0).unwrap();
    let sale = create_sale(&mut conn, now).unwrap();
    let sale = add_load(
        &mut conn,
        sale.id,
        NewELoadLine {
            brand: LoadBrand::Tnt,
            kind: LoadKind::Regular {
                amount: cents("50.00"),
            },
            recipient: PhoneNumber::parse("09181234567").unwrap(),
        },
    )
    .unwrap();
    assert_eq!(sale.loads[0].price, cents("52.00"));
}
