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
    assert_eq!(get_promo(&conn, PromoId::new(999)).unwrap(), None);

    let created = create_promo(
        &mut conn,
        NewPromo {
            brand: LoadBrand::Globe,
            code: "  GO50 ".into(),
            description: Some(" 5GB all-access, 3 days ".into()),
            load_amount: cents("50.00"),
            status: ProductStatus::Active,
        },
    )
    .unwrap();

    assert_eq!(created.brand, LoadBrand::Globe);
    assert_eq!(created.code, "GO50");
    assert_eq!(created.description.as_deref(), Some("5GB all-access, 3 days"));
    assert_eq!(created.load_amount, cents("50.00"));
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
            status: ProductStatus::Inactive,
        },
    )
    .unwrap();

    assert_eq!(updated.id, created.id);
    assert_eq!(updated.brand, LoadBrand::Tm);
    assert_eq!(updated.code, "EZ50");
    assert_eq!(updated.description, None);
    assert_eq!(updated.load_amount, cents("50.00"));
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
    assert_eq!(
        get_promo(&conn, tnt_same_code.id).unwrap(),
        Some(tnt_same_code.clone())
    );

    // Missing ID on update returns PromoNotFound.
    let missing = update_promo(
        &mut conn,
        Promo {
            id: PromoId::new(9999),
            ..first
        },
    )
    .unwrap_err();
    assert!(matches!(missing, ELoadOpError::PromoNotFound(id) if id == PromoId::new(9999)));

    // Validation errors surface before DB writes.
    let zero_amount = create_promo(
        &mut conn,
        NewPromo {
            brand: LoadBrand::Globe,
            code: "BAD10".into(),
            description: None,
            load_amount: PriceCents::ZERO,
            status: ProductStatus::Active,
        },
    )
    .unwrap_err();
    assert!(matches!(
        zero_amount,
        ELoadOpError::ELoad(ELoadError::ZeroLoadAmount)
    ));

    // Price overflow checks across create_promo, set_markup, and update_promo.
    set_markup(&mut conn, Network::Globe, pct("4")).unwrap();
    let max_promo_err = create_promo(
        &mut conn,
        NewPromo {
            brand: LoadBrand::Globe,
            code: "HUGE".into(),
            description: None,
            load_amount: PriceCents::from_cents(u32::MAX),
            status: ProductStatus::Active,
        },
    )
    .unwrap_err();
    assert!(matches!(max_promo_err, ELoadOpError::PriceOverflow));

    let max_tnt = create_promo(
        &mut conn,
        NewPromo {
            brand: LoadBrand::Tnt,
            code: "MAXTNT".into(),
            description: None,
            load_amount: PriceCents::from_cents(u32::MAX),
            status: ProductStatus::Active,
        },
    )
    .unwrap();
    let markup_overflow = set_markup(&mut conn, Network::Smart, pct("1")).unwrap_err();
    assert!(matches!(markup_overflow, ELoadOpError::PriceOverflow));
    assert_eq!(get_markup(&conn, Network::Smart).unwrap(), MarkupRate::ZERO);

    let update_overflow = update_promo(
        &mut conn,
        Promo {
            brand: LoadBrand::Globe,
            ..max_tnt.clone()
        },
    )
    .unwrap_err();
    assert!(matches!(update_overflow, ELoadOpError::PriceOverflow));
    assert_eq!(get_promo(&conn, max_tnt.id).unwrap(), Some(max_tnt));
    assert_eq!(
        get_promo(&conn, tnt_same_code.id).unwrap(),
        Some(tnt_same_code)
    );
}

#[test]
fn markup_ops_default_to_zero_update_validate_bounds_and_price_regular_and_promo_loads() {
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

    let tnt_promo = create_promo(
        &mut conn,
        NewPromo {
            brand: LoadBrand::Tnt,
            code: "SURFSAYA20".into(),
            description: None,
            load_amount: cents("20.00"),
            status: ProductStatus::Active,
        },
    )
    .unwrap();
    let tm_promo = create_promo(
        &mut conn,
        NewPromo {
            brand: LoadBrand::Tm,
            code: "EZ75".into(),
            description: None,
            load_amount: cents("75.00"),
            status: ProductStatus::Active,
        },
    )
    .unwrap();

    // Feeds regular and promo e-load pricing in sale::add_load
    // TNT uses Smart 4%: ₱50 -> ₱52.00, ₱20 -> ₱21.00; TM uses Globe 2%: ₱75 -> ₱77.00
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

    let sale = add_load(
        &mut conn,
        sale.id,
        NewELoadLine {
            brand: LoadBrand::Tnt,
            kind: LoadKind::Promo(tnt_promo.id),
            recipient: PhoneNumber::parse("09181234567").unwrap(),
        },
    )
    .unwrap();
    assert_eq!(sale.loads[1].price, cents("21.00"));

    let sale = add_load(
        &mut conn,
        sale.id,
        NewELoadLine {
            brand: LoadBrand::Tm,
            kind: LoadKind::Promo(tm_promo.id),
            recipient: PhoneNumber::parse("09171234567").unwrap(),
        },
    )
    .unwrap();
    assert_eq!(sale.loads[2].price, cents("77.00"));

    // Updating Smart markup to 10% reprices future TNT promo lines (₱20 -> ₱22.00)
    // without mutating already-snapshotted lines in the sale.
    set_markup(&mut conn, Network::Smart, pct("10")).unwrap();
    let sale = add_load(
        &mut conn,
        sale.id,
        NewELoadLine {
            brand: LoadBrand::Tnt,
            kind: LoadKind::Promo(tnt_promo.id),
            recipient: PhoneNumber::parse("09181234567").unwrap(),
        },
    )
    .unwrap();
    assert_eq!(sale.loads[1].price, cents("21.00"));
    assert_eq!(sale.loads[3].price, cents("22.00"));
}
