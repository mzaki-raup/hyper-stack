-- HyperStack bench: shop.page_views. A counter can only be added to, so
-- seed-cassandra.sh runs this file only while the table is empty; a re-run
-- leaves the figures alone.

UPDATE shop.page_views SET views = views + 18400, unique_visitors = unique_visitors + 9120 WHERE site = 'shop' AND page = '/';
UPDATE shop.page_views SET views = views + 7310, unique_visitors = unique_visitors + 4405 WHERE site = 'shop' AND page = '/products';
UPDATE shop.page_views SET views = views + 2954, unique_visitors = unique_visitors + 2011 WHERE site = 'shop' AND page = '/cart';
UPDATE shop.page_views SET views = views + 1207, unique_visitors = unique_visitors + 1150 WHERE site = 'shop' AND page = '/checkout';
UPDATE shop.page_views SET views = views + 640, unique_visitors = unique_visitors + 388 WHERE site = 'docs' AND page = '/';
UPDATE shop.page_views SET views = views + 5000000000, unique_visitors = unique_visitors + 3 WHERE site = 'docs' AND page = '/api';
