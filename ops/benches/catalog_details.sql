-- Synthetic SQLite read projection over seed_catalog.py --cards.
-- IDs are deterministic, with two attributes and four options per dictionary.
CREATE TABLE product_attributes (
 id BLOB PRIMARY KEY, tenant_id BLOB, code TEXT, value_type TEXT DEFAULT 'select',
 scope TEXT DEFAULT 'variant', archived_at INTEGER, is_localized INTEGER,
 position INTEGER, show_on_storefront INTEGER, is_filterable INTEGER,
 is_searchable INTEGER, is_sortable INTEGER
);
INSERT INTO product_attributes(id,tenant_id,code)
 SELECT unhex(printf('%032x',a)),unhex(printf('%032x',1)),name
 FROM (SELECT 1 a,'color' name UNION ALL SELECT 2,'size');
CREATE TABLE product_attribute_options(id BLOB PRIMARY KEY,tenant_id BLOB,attribute_id BLOB,code TEXT,archived_at INTEGER);
INSERT INTO product_attribute_options
 SELECT unhex(printf('%032x',k)),unhex(printf('%032x',1)),unhex(printf('%032x',1+(k-1)/2)),name,NULL
 FROM (SELECT 1 k,'blue' name UNION ALL SELECT 2,'red' UNION ALL SELECT 3,'M' UNION ALL SELECT 4,'L');
CREATE TABLE product_attribute_translations(attribute_id BLOB,locale TEXT,label TEXT);
CREATE TABLE product_attribute_option_translations(option_id BLOB,locale TEXT,label TEXT);
CREATE TABLE product_attribute_values(product_id BLOB,id BLOB,attribute_id BLOB,tenant_id BLOB,
 detached_at INTEGER,value_text TEXT,value_integer INTEGER,value_decimal TEXT,value_boolean INTEGER,
 value_date TEXT,value_datetime TEXT);
CREATE TABLE product_variants(
 id BLOB PRIMARY KEY,product_id BLOB,tenant_id BLOB,image_id BLOB,sku TEXT,barcode TEXT,
 shipping_profile_slug TEXT,ean TEXT,upc TEXT,inventory_policy TEXT,inventory_management TEXT,
 inventory_quantity INTEGER,weight TEXT,weight_unit TEXT,combination_identity TEXT,
 position INTEGER,created_at INTEGER,updated_at INTEGER,revision INTEGER,index_revision INTEGER
) WITHOUT ROWID;
CREATE INDEX variant_parent ON product_variants(product_id,position);
CREATE TABLE product_variant_axes(id BLOB PRIMARY KEY,tenant_id BLOB,product_id BLOB,attribute_id BLOB,position INTEGER,
 UNIQUE(product_id,attribute_id)) WITHOUT ROWID;
CREATE TABLE product_variant_axis_values(tenant_id BLOB,axis_id BLOB,option_id BLOB,position INTEGER,
 PRIMARY KEY(axis_id,option_id)) WITHOUT ROWID;
CREATE TABLE product_variant_attribute_values(id INTEGER PRIMARY KEY,tenant_id BLOB,variant_id BLOB,
 attribute_id BLOB,detached_at INTEGER,UNIQUE(variant_id,attribute_id));
CREATE TABLE product_variant_attribute_value_options(tenant_id BLOB,value_id INTEGER PRIMARY KEY,option_id BLOB);
INSERT INTO product_variants
 SELECT unhex(printf('%032x',o.sku)),o.product_id,p.tenant_id,unhex(printf('%032x',o.sku/2)),
 cast(o.sku AS TEXT),NULL,NULL,NULL,NULL,'deny','manual',o.stock,NULL,NULL,NULL,
 o.sku%4,p.created_at,p.updated_at,1,1
 FROM fixture_offers o JOIN products p ON p.id=o.product_id;
INSERT INTO product_variant_axes
 SELECT unhex(printf('%032x',sku/2)),tenant_id,product_id,unhex(printf('%032x',1+position/2)),position/2
 FROM product_variants WHERE position IN (0,2);
INSERT INTO product_variant_axis_values
 SELECT a.tenant_id,a.id,o.id,CASE WHEN o.code IN ('blue','M') THEN 0 ELSE 1 END
 FROM product_variant_axes a JOIN product_attribute_options o ON o.attribute_id=a.attribute_id;
INSERT INTO product_variant_attribute_values
 SELECT cast(v.sku AS INTEGER)*2+k,v.tenant_id,v.id,unhex(printf('%032x',k+1)),NULL
 FROM product_variants v CROSS JOIN (SELECT 0 k UNION ALL SELECT 1);
INSERT INTO product_variant_attribute_value_options
 SELECT tenant_id,id,unhex(printf('%032x',CASE WHEN id%2=0 THEN 1+(id/4)%2 ELSE 3+(id/2)%2 END))
 FROM product_variant_attribute_values;
