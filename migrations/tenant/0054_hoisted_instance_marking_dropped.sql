-- ============================================================================
-- 0054: Hoisted instance marking dropped
-- ============================================================================
-- Every branch has marked its hoisted rows, so nothing calls the function of
-- the `hoisted_instance_marking` schema again. It is dropped by name, and the
-- schema after it without `cascade`, so a function left out fails the
-- migration rather than outlive the marking.
-- ============================================================================
drop function hoisted_instance_marking.location_key;

drop schema hoisted_instance_marking;
