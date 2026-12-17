-- The bar chart a Lens draws above its table: JSON of `models::lens::LensChart`.
-- NULL = the Lens has no chart.
ALTER TABLE lenses ADD COLUMN chart_json TEXT;
