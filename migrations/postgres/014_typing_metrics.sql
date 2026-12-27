-- Typing module metrics: WPM + keystroke accuracy per set,
-- best WPM per skill. 0 = not a typing set / none yet.
ALTER TABLE sets_completed ADD COLUMN typing_wpm DOUBLE PRECISION NOT NULL DEFAULT 0;
ALTER TABLE sets_completed ADD COLUMN typing_accuracy DOUBLE PRECISION NOT NULL DEFAULT 0;
ALTER TABLE module_best ADD COLUMN best_wpm DOUBLE PRECISION NOT NULL DEFAULT 0;
