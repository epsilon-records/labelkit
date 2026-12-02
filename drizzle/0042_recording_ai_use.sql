ALTER TABLE "recordings" ADD COLUMN "ai_use" text;--> statement-breakpoint
ALTER TABLE "recordings" ADD COLUMN "ai_use_parts" text[] DEFAULT '{}'::text[] NOT NULL;--> statement-breakpoint
ALTER TABLE "recordings" ADD CONSTRAINT "recordings_ai_use_values" CHECK ("recordings"."ai_use" IS NULL OR "recordings"."ai_use" IN ('none', 'partly', 'all'));--> statement-breakpoint
ALTER TABLE "recordings" ADD CONSTRAINT "recordings_ai_use_parts_values" CHECK ("recordings"."ai_use_parts" <@ ARRAY['vocals', 'instruments', 'post_production']::text[]
				AND (COALESCE("recordings"."ai_use" IN ('partly', 'all'), false) OR cardinality("recordings"."ai_use_parts") = 0));