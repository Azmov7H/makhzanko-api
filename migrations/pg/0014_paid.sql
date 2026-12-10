-- Whether a sale or a purchase was settled on the spot.
--
-- A shop sells for cash and on credit, and buys the same way. Until now every
-- sale was treated as cash and every purchase as owed to the supplier. The flag
-- says which one it was; a row written without it stays cash, so nothing that
-- already works changes meaning.

alter table sales add column paid boolean not null default true;
alter table purchases add column paid boolean not null default true;
