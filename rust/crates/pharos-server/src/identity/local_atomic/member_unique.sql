-- One membership row per (organization, user). Tenant authorization depends on
-- this (ADR-0006); the generated upstream schema does not declare it. Creating
-- the index fails, and the migration is refused, if duplicate rows already exist.
CREATE UNIQUE INDEX member_organization_user_unique ON member ("organizationId", "userId");
