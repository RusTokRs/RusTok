CREATE OR REPLACE FUNCTION forum_validate_reply_creation()
RETURNS trigger AS $$
DECLARE
    topic_status text;
    topic_locked boolean;
BEGIN
    SELECT status::text, is_locked
      INTO topic_status, topic_locked
      FROM forum_topics
     WHERE tenant_id = NEW.tenant_id
       AND id = NEW.topic_id;

    IF topic_locked THEN
        RAISE EXCEPTION 'forum topic is locked';
    END IF;
    IF topic_status IS NOT NULL AND topic_status <> 'open' THEN
        RAISE EXCEPTION 'forum topic is not open';
    END IF;

    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE OR REPLACE FUNCTION forum_enforce_topic_public_reply_count()
RETURNS trigger AS $$
DECLARE
    actual_count integer;
    actual_last_reply_at timestamptz;
BEGIN
    SELECT COUNT(*)::integer, MAX(created_at)
      INTO actual_count, actual_last_reply_at
      FROM forum_replies
     WHERE tenant_id = NEW.tenant_id
       AND topic_id = NEW.id
       AND status = 'approved';

    NEW.reply_count := actual_count;
    NEW.last_reply_at := actual_last_reply_at;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE OR REPLACE FUNCTION forum_enforce_category_public_reply_count()
RETURNS trigger AS $$
DECLARE
    actual_count integer;
BEGIN
    SELECT COUNT(*)::integer
      INTO actual_count
      FROM forum_replies reply
      JOIN forum_topics topic
        ON topic.tenant_id = reply.tenant_id
       AND topic.id = reply.topic_id
     WHERE topic.tenant_id = NEW.tenant_id
       AND topic.category_id = NEW.id
       AND reply.status = 'approved';

    NEW.reply_count := actual_count;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE OR REPLACE FUNCTION forum_enforce_user_public_reply_count()
RETURNS trigger AS $$
DECLARE
    actual_count integer;
BEGIN
    SELECT COUNT(*)::integer
      INTO actual_count
      FROM forum_replies
     WHERE tenant_id = NEW.tenant_id
       AND author_id = NEW.user_id
       AND status = 'approved';

    NEW.reply_count := actual_count;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS forum_01_reply_creation_guard ON forum_replies;
CREATE TRIGGER forum_01_reply_creation_guard
BEFORE INSERT ON forum_replies
FOR EACH ROW EXECUTE FUNCTION forum_validate_reply_creation();

DROP TRIGGER IF EXISTS forum_00_replies_publication_lock ON forum_replies;
CREATE TRIGGER forum_00_replies_publication_lock
BEFORE UPDATE OF status, tenant_id, topic_id, author_id ON forum_replies
FOR EACH ROW EXECUTE FUNCTION forum_lock_reply_counter_mutation();

DROP TRIGGER IF EXISTS forum_90_topics_public_reply_count ON forum_topics;
CREATE TRIGGER forum_90_topics_public_reply_count
BEFORE INSERT OR UPDATE OF reply_count ON forum_topics
FOR EACH ROW EXECUTE FUNCTION forum_enforce_topic_public_reply_count();

DROP TRIGGER IF EXISTS forum_90_categories_public_reply_count ON forum_categories;
CREATE TRIGGER forum_90_categories_public_reply_count
BEFORE INSERT OR UPDATE OF reply_count ON forum_categories
FOR EACH ROW EXECUTE FUNCTION forum_enforce_category_public_reply_count();

DROP TRIGGER IF EXISTS forum_90_user_stats_public_reply_count ON forum_user_stats;
CREATE TRIGGER forum_90_user_stats_public_reply_count
BEFORE INSERT OR UPDATE OF reply_count, tenant_id, user_id ON forum_user_stats
FOR EACH ROW EXECUTE FUNCTION forum_enforce_user_public_reply_count();
