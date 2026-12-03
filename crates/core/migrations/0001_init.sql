------------------------------------------------------------ goods
CREATE TABLE product (
    id                   INTEGER PRIMARY KEY,
    name                 TEXT    NOT NULL CHECK (length(trim(name)) > 0),
    category             TEXT    NOT NULL
                         CHECK (category IN ('medicine','cosmetics','food','beverage','misc')),
    brand_name           TEXT    CHECK (brand_name IS NULL OR length(trim(brand_name)) > 0),
    strength             TEXT    CHECK (strength IS NULL OR length(trim(strength)) > 0),
    size                 TEXT,
    markup_bp            INTEGER NOT NULL CHECK (markup_bp BETWEEN 0 AND 100000),
    price_override_cents INTEGER CHECK (price_override_cents IS NULL OR price_override_cents >= 0),
    status               TEXT    NOT NULL DEFAULT 'active' CHECK (status IN ('active','inactive')),
    CHECK (category = 'medicine' OR brand_name IS NULL),
    CHECK ((category = 'medicine') = (strength IS NOT NULL))
) STRICT;
CREATE INDEX product_name ON product(name);

CREATE TABLE stock_batch (
    id               INTEGER PRIMARY KEY,
    product_id       INTEGER NOT NULL REFERENCES product(id),
    qty_received     INTEGER NOT NULL CHECK (qty_received > 0),
    qty_on_hand      INTEGER NOT NULL CHECK (qty_on_hand BETWEEN 0 AND qty_received),
    qty_discarded    INTEGER NOT NULL DEFAULT 0 CHECK (qty_discarded BETWEEN 0 AND qty_received),
    total_cost_cents INTEGER NOT NULL CHECK (total_cost_cents >= 0),
    unit_cost_cents  INTEGER NOT NULL
                     CHECK (unit_cost_cents = (total_cost_cents + qty_received - 1) / qty_received),
    expiry_date      TEXT    CHECK (expiry_date IS NULL OR date(expiry_date) = expiry_date),
    received_at      TEXT    NOT NULL,
    discarded_at     TEXT,
    CHECK ((qty_discarded > 0) = (discarded_at IS NOT NULL)),
    CHECK (qty_on_hand + qty_discarded <= qty_received)
) STRICT;
CREATE INDEX stock_batch_product_expiry ON stock_batch(product_id, expiry_date);

------------------------------------------------------------ e-load catalog
CREATE TABLE eload_promo (
    id                INTEGER PRIMARY KEY,
    brand             TEXT    NOT NULL CHECK (brand IN ('smart','tnt','globe','tm')),
    code              TEXT    NOT NULL CHECK (length(trim(code)) > 0),
    description       TEXT,
    load_amount_cents INTEGER NOT NULL CHECK (load_amount_cents > 0),
    price_cents       INTEGER NOT NULL CHECK (price_cents >= load_amount_cents),
    status            TEXT    NOT NULL DEFAULT 'active' CHECK (status IN ('active','inactive')),
    UNIQUE (brand, code)
) STRICT;

-- markup on regular load per network, in basis points: 200 = 2.00%
-- TNT loads use the 'smart' rate, TM loads use the 'globe' rate
CREATE TABLE eload_markup (
    network TEXT    PRIMARY KEY CHECK (network IN ('smart','globe')),
    rate_bp INTEGER NOT NULL CHECK (rate_bp BETWEEN 0 AND 10000)
) STRICT;
INSERT INTO eload_markup (network, rate_bp) VALUES ('smart', 0), ('globe', 0);

------------------------------------------------------------ sales
CREATE TABLE sale (
    id         INTEGER PRIMARY KEY,
    created_at TEXT NOT NULL,
    status     TEXT NOT NULL DEFAULT 'new'
               CHECK (status IN ('new','ongoing','paused','completed','cancelled')),
    closed_at  TEXT,
    CHECK ((status IN ('completed','cancelled')) = (closed_at IS NOT NULL))
) STRICT;
CREATE INDEX sale_status     ON sale(status);
CREATE INDEX sale_created_at ON sale(created_at);

CREATE TABLE goods_line (
    id               INTEGER PRIMARY KEY,
    sale_id          INTEGER NOT NULL REFERENCES sale(id) ON DELETE CASCADE,
    product_id       INTEGER NOT NULL REFERENCES product(id),
    qty              INTEGER NOT NULL CHECK (qty > 0),
    unit_cost_cents  INTEGER NOT NULL CHECK (unit_cost_cents >= 0), -- snapshotted at sale time for profit reports
    unit_price_cents INTEGER NOT NULL CHECK (unit_price_cents >= 0),
    UNIQUE (sale_id, product_id)
) STRICT;
CREATE INDEX goods_line_sale    ON goods_line(sale_id);
CREATE INDEX goods_line_product ON goods_line(product_id);

CREATE TABLE goods_line_batch (
    sale_id    INTEGER NOT NULL,
    product_id INTEGER NOT NULL,
    batch_id   INTEGER NOT NULL REFERENCES stock_batch(id),
    qty        INTEGER NOT NULL CHECK (qty > 0),
    PRIMARY KEY (sale_id, product_id, batch_id),
    FOREIGN KEY (sale_id, product_id) REFERENCES goods_line(sale_id, product_id) ON DELETE CASCADE
) STRICT;
CREATE INDEX goods_line_batch_batch ON goods_line_batch(batch_id);

CREATE TABLE eload_line (
    id                INTEGER PRIMARY KEY,
    sale_id           INTEGER NOT NULL REFERENCES sale(id) ON DELETE CASCADE,
    line_no           INTEGER NOT NULL CHECK (line_no > 0),
    brand             TEXT    NOT NULL CHECK (brand IN ('smart','tnt','globe','tm')),
    promo_id          INTEGER REFERENCES eload_promo(id),          -- NULL = regular load
    recipient         TEXT    NOT NULL
                      CHECK (recipient GLOB '09[0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]'),
    load_amount_cents INTEGER NOT NULL CHECK (load_amount_cents > 0), -- send amount (regular) or promo cost snapshot
    price_cents       INTEGER NOT NULL CHECK (price_cents >= load_amount_cents),
    status            TEXT    NOT NULL DEFAULT 'pending'
                      CHECK (status IN ('pending','sent','failed')),
    reference         TEXT,
    resolved_at       TEXT,
    CHECK ((status IN ('sent','failed')) = (resolved_at IS NOT NULL)),
    CHECK (reference IS NULL OR status = 'sent'),
    UNIQUE (sale_id, line_no)
) STRICT;
CREATE INDEX eload_line_sale      ON eload_line(sale_id);
CREATE INDEX eload_line_pending   ON eload_line(status) WHERE status = 'pending';
CREATE INDEX eload_line_recipient ON eload_line(recipient);

------------------------------------------------------------ sale rules
CREATE TRIGGER sale_closed_is_final
BEFORE UPDATE OF status, closed_at ON sale
WHEN OLD.status IN ('completed','cancelled')
BEGIN SELECT RAISE(ABORT, 'completed or cancelled sales are final'); END;

CREATE TRIGGER sale_no_pending_loads
BEFORE UPDATE OF status ON sale
WHEN NEW.status = 'completed'
 AND EXISTS (SELECT 1 FROM eload_line WHERE sale_id = NEW.id AND status = 'pending')
BEGIN SELECT RAISE(ABORT, 'mark every load sent or failed before completing'); END;

CREATE TRIGGER sale_keep_completed
BEFORE DELETE ON sale WHEN OLD.status = 'completed'
BEGIN SELECT RAISE(ABORT, 'completed sales cannot be deleted'); END;

CREATE TRIGGER goods_line_open_sale
BEFORE INSERT ON goods_line
WHEN (SELECT status FROM sale WHERE id = NEW.sale_id) IN ('completed','cancelled')
BEGIN SELECT RAISE(ABORT, 'sale is closed; start a new sale'); END;

CREATE TRIGGER eload_line_open_sale
BEFORE INSERT ON eload_line
WHEN (SELECT status FROM sale WHERE id = NEW.sale_id) IN ('completed','cancelled')
BEGIN SELECT RAISE(ABORT, 'sale is closed; start a new sale'); END;

CREATE TRIGGER eload_line_promo_brand_matches
BEFORE INSERT ON eload_line
WHEN NEW.promo_id IS NOT NULL
 AND (SELECT brand FROM eload_promo WHERE id = NEW.promo_id) IS NOT NEW.brand
BEGIN SELECT RAISE(ABORT, 'promo brand does not match line brand'); END;

CREATE TRIGGER sale_no_cancel_with_sent_loads
BEFORE UPDATE OF status ON sale
WHEN NEW.status = 'cancelled'
 AND EXISTS (SELECT 1 FROM eload_line WHERE sale_id = NEW.id AND status = 'sent')
BEGIN SELECT RAISE(ABORT, 'cannot cancel a sale with sent loads'); END;

CREATE TRIGGER sale_complete_not_empty
BEFORE UPDATE OF status ON sale
WHEN NEW.status = 'completed'
 AND NOT EXISTS (SELECT 1 FROM goods_line WHERE sale_id = NEW.id)
 AND NOT EXISTS (SELECT 1 FROM eload_line WHERE sale_id = NEW.id AND status = 'sent')
BEGIN SELECT RAISE(ABORT, 'cannot complete an empty sale'); END;

CREATE TRIGGER goods_line_no_update_closed
BEFORE UPDATE ON goods_line
WHEN OLD.sale_id <> NEW.sale_id
  OR (SELECT status FROM sale WHERE id = OLD.sale_id) IN ('completed','cancelled')
BEGIN SELECT RAISE(ABORT, 'closed sale lines cannot be modified'); END;

CREATE TRIGGER goods_line_no_delete_closed
BEFORE DELETE ON goods_line
WHEN (SELECT status FROM sale WHERE id = OLD.sale_id) IN ('completed','cancelled')
BEGIN SELECT RAISE(ABORT, 'closed sale lines cannot be deleted'); END;

CREATE TRIGGER eload_line_no_update_closed
BEFORE UPDATE ON eload_line
WHEN OLD.sale_id <> NEW.sale_id
  OR (SELECT status FROM sale WHERE id = OLD.sale_id) IN ('completed','cancelled')
BEGIN SELECT RAISE(ABORT, 'closed sale lines cannot be modified'); END;

CREATE TRIGGER eload_line_no_delete_closed
BEFORE DELETE ON eload_line
WHEN (SELECT status FROM sale WHERE id = OLD.sale_id) IN ('completed','cancelled')
BEGIN SELECT RAISE(ABORT, 'closed sale lines cannot be deleted'); END;

CREATE TRIGGER eload_line_resolved_is_final
BEFORE UPDATE ON eload_line
WHEN OLD.status IN ('sent','failed')
BEGIN SELECT RAISE(ABORT, 'resolved load lines are final'); END;

CREATE TRIGGER eload_line_no_delete_sent
BEFORE DELETE ON eload_line
WHEN OLD.status = 'sent'
BEGIN SELECT RAISE(ABORT, 'sent load lines cannot be deleted'); END;

CREATE TRIGGER goods_line_batch_open_sale
BEFORE INSERT ON goods_line_batch
WHEN (SELECT status FROM sale WHERE id = NEW.sale_id) IN ('completed','cancelled')
BEGIN SELECT RAISE(ABORT, 'sale is closed; start a new sale'); END;

CREATE TRIGGER goods_line_batch_no_update
BEFORE UPDATE ON goods_line_batch
BEGIN SELECT RAISE(ABORT, 'goods line batch records cannot be modified'); END;

CREATE TRIGGER goods_line_batch_no_delete
BEFORE DELETE ON goods_line_batch
WHEN (SELECT status FROM sale WHERE id = OLD.sale_id) IN ('completed','cancelled')
BEGIN SELECT RAISE(ABORT, 'closed sale batch records cannot be deleted'); END;

------------------------------------------------------------ refunds
CREATE TABLE refund (
    id         INTEGER PRIMARY KEY,
    sale_id    INTEGER NOT NULL REFERENCES sale(id),
    created_at TEXT    NOT NULL,
    reason     TEXT    NOT NULL CHECK (length(trim(reason)) > 0)
) STRICT;
CREATE INDEX refund_sale ON refund(sale_id);

CREATE TABLE refund_line (
    id               INTEGER PRIMARY KEY,
    refund_id        INTEGER NOT NULL REFERENCES refund(id),
    product_id       INTEGER NOT NULL REFERENCES product(id),
    qty              INTEGER NOT NULL CHECK (qty > 0),
    unit_price_cents INTEGER NOT NULL CHECK (unit_price_cents >= 0),
    UNIQUE (refund_id, product_id)
) STRICT;
CREATE INDEX refund_line_refund  ON refund_line(refund_id);
CREATE INDEX refund_line_product ON refund_line(product_id);

CREATE TABLE refund_line_batch (
    refund_id  INTEGER NOT NULL,
    product_id INTEGER NOT NULL,
    batch_id   INTEGER NOT NULL REFERENCES stock_batch(id),
    qty        INTEGER NOT NULL CHECK (qty > 0),
    PRIMARY KEY (refund_id, product_id, batch_id),
    FOREIGN KEY (refund_id, product_id) REFERENCES refund_line(refund_id, product_id)
) STRICT;
CREATE INDEX refund_line_batch_batch ON refund_line_batch(batch_id);

CREATE TRIGGER refund_completed_sale_only
BEFORE INSERT ON refund
WHEN (SELECT status FROM sale WHERE id = NEW.sale_id) IS NOT 'completed'
BEGIN SELECT RAISE(ABORT, 'only completed sales can be refunded'); END;

CREATE TRIGGER refund_no_update
BEFORE UPDATE ON refund
BEGIN SELECT RAISE(ABORT, 'refund records are final'); END;

CREATE TRIGGER refund_no_delete
BEFORE DELETE ON refund
BEGIN SELECT RAISE(ABORT, 'refund records cannot be deleted'); END;

CREATE TRIGGER refund_line_valid_goods_and_qty
BEFORE INSERT ON refund_line
WHEN NOT EXISTS (
    SELECT 1
    FROM refund r
    JOIN goods_line gl ON gl.sale_id = r.sale_id AND gl.product_id = NEW.product_id
    WHERE r.id = NEW.refund_id
      AND gl.unit_price_cents = NEW.unit_price_cents
      AND COALESCE((
          SELECT SUM(rl.qty)
          FROM refund r2
          JOIN refund_line rl ON rl.refund_id = r2.id
          WHERE r2.sale_id = r.sale_id AND rl.product_id = NEW.product_id
      ), 0) + NEW.qty <= gl.qty
)
BEGIN SELECT RAISE(ABORT, 'refund line exceeds sold quantity or mismatches sale goods'); END;

CREATE TRIGGER refund_line_no_update
BEFORE UPDATE ON refund_line
BEGIN SELECT RAISE(ABORT, 'refund lines are final'); END;

CREATE TRIGGER refund_line_no_delete
BEFORE DELETE ON refund_line
BEGIN SELECT RAISE(ABORT, 'refund lines cannot be deleted'); END;

CREATE TRIGGER refund_line_batch_valid_slot
BEFORE INSERT ON refund_line_batch
WHEN NOT EXISTS (
    SELECT 1
    FROM refund r
    JOIN refund_line rl
      ON rl.refund_id = r.id
     AND rl.product_id = NEW.product_id
    JOIN goods_line_batch glb
      ON glb.sale_id = r.sale_id
     AND glb.product_id = NEW.product_id
     AND glb.batch_id = NEW.batch_id
    WHERE r.id = NEW.refund_id
      AND COALESCE((
          SELECT SUM(rlb.qty)
          FROM refund r2
          JOIN refund_line_batch rlb ON rlb.refund_id = r2.id
          WHERE r2.sale_id = r.sale_id
            AND rlb.product_id = NEW.product_id
            AND rlb.batch_id = NEW.batch_id
      ), 0) + NEW.qty <= glb.qty
      AND COALESCE((
          SELECT SUM(rlb2.qty)
          FROM refund_line_batch rlb2
          WHERE rlb2.refund_id = NEW.refund_id
            AND rlb2.product_id = NEW.product_id
      ), 0) + NEW.qty <= rl.qty
)
BEGIN SELECT RAISE(ABORT, 'refund batch allocation exceeds sold batch deduction'); END;

CREATE TRIGGER refund_line_batch_no_update
BEFORE UPDATE ON refund_line_batch
BEGIN SELECT RAISE(ABORT, 'refund batch records are final'); END;

CREATE TRIGGER refund_line_batch_no_delete
BEFORE DELETE ON refund_line_batch
BEGIN SELECT RAISE(ABORT, 'refund batch records cannot be deleted'); END;

------------------------------------------------------------ views
CREATE VIEW product_stock AS
SELECT p.id                                                AS product_id,
       COALESCE(SUM(b.qty_on_hand), 0)                     AS on_hand,
       MIN(b.expiry_date) FILTER (WHERE b.qty_on_hand > 0) AS next_expiry
FROM product p
LEFT JOIN stock_batch b ON b.product_id = p.id
GROUP BY p.id;

-- failed loads are not charged
CREATE VIEW sale_total AS
SELECT sub.sale_id,
       sub.goods_cents,
       sub.goods_cents + sub.eload_cents AS total_cents,
       sub.refunded_cents
FROM (
    SELECT s.id AS sale_id,
           COALESCE((SELECT SUM(qty * unit_price_cents) FROM goods_line WHERE sale_id = s.id), 0) AS goods_cents,
           COALESCE((SELECT SUM(price_cents) FROM eload_line
                     WHERE sale_id = s.id AND status <> 'failed'), 0) AS eload_cents,
           COALESCE((SELECT SUM(rl.qty * rl.unit_price_cents)
                     FROM refund rf
                     JOIN refund_line rl ON rl.refund_id = rf.id
                     WHERE rf.sale_id = s.id), 0) AS refunded_cents
    FROM sale s
) sub;
