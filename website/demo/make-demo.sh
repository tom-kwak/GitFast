#!/usr/bin/env bash
# Builds a demo repository with history, tags, worktrees in several states,
# and one in-progress merge conflict, for website screenshots.
set -euo pipefail
ROOT="${1:?root dir}"
rm -rf "$ROOT"; mkdir -p "$ROOT"
R="$ROOT/shopfront"
mkdir -p "$R" && cd "$R"
git init -q -b main
git config user.name "Dana Park"; git config user.email "dana@example.com"

n=0
c() { # c "message" author
  n=$((n+1))
  local who="${2:-Dana Park}"
  local d; d=$(date -v-$((40-n))d -v-$(( (n*37)%12 ))H "+%Y-%m-%dT%H:%M:%S")
  GIT_AUTHOR_DATE="$d" GIT_COMMITTER_DATE="$d" git -c user.name="$who" commit -q -am "$1" 2>/dev/null || \
  GIT_AUTHOR_DATE="$d" GIT_COMMITTER_DATE="$d" git -c user.name="$who" commit -q -m "$1"
}
w() { mkdir -p "$(dirname "$1")"; cat > "$1"; git add "$1"; }

w README.md <<'EOF'
# shopfront

A small storefront: catalog, cart and checkout.
EOF
w package.json <<'EOF'
{
  "name": "shopfront",
  "version": "0.1.0",
  "scripts": { "dev": "vite", "build": "vite build", "test": "vitest" }
}
EOF
c "Initial commit"

w src/catalog.ts <<'EOF'
export interface Product {
  id: string;
  name: string;
  price: number;
}

export const products: Product[] = [
  { id: "mug", name: "Enamel mug", price: 18 },
  { id: "tote", name: "Canvas tote", price: 24 },
  { id: "cap", name: "Wool cap", price: 32 },
];
EOF
c "Add product catalog"

w src/cart.ts <<'EOF'
import { Product } from "./catalog";

export interface Line {
  product: Product;
  qty: number;
}

export function total(lines: Line[]): number {
  let sum = 0;
  for (const l of lines) sum += l.product.price;
  return sum;
}
EOF
c "Add cart with total" "Minho Lee"

w src/theme.css <<'EOF'
:root {
  --bg: #ffffff;
  --fg: #1f2328;
  --accent: #5b5bd6;
}

body {
  background: var(--bg);
  color: var(--fg);
  font-family: system-ui, sans-serif;
}
EOF
c "Add base theme"

w src/header.ts <<'EOF'
export function header(count: number): string {
  return `<header><a href="/">shopfront</a><span>cart (${count})</span></header>`;
}
EOF
c "Add header with cart count" "Minho Lee"
git tag v0.1.0

w src/pricing.ts <<'EOF'
import { Line, total } from "./cart";

export const TAX_RATE = 0.08;
export const FREE_SHIPPING_FROM = 60;

export interface Quote {
  subtotal: number;
  tax: number;
  shipping: number;
  total: number;
}

export function round(amount: number): number {
  return Math.round(amount * 100) / 100;
}

export function withTax(amount: number): number {
  return round(amount * (1 + TAX_RATE));
}

export function shipping(subtotal: number): number {
  if (subtotal >= FREE_SHIPPING_FROM) return 0;
  return 6;
}

export function quote(lines: Line[]): Quote {
  const subtotal = total(lines);
  const tax = round(subtotal * TAX_RATE);
  const cost = shipping(subtotal);
  return { subtotal, tax, shipping: cost, total: subtotal + tax + cost };
}
EOF
c "Add tax calculation"
w src/format.ts <<'EOF'
export function money(n: number): string {
  return `$${n.toFixed(2)}`;
}
EOF
c "Format prices as money" "Sara Kim"

# fix/cart-total: merged with a merge commit
git switch -q -c fix/cart-total
sed -i '' 's/sum += l.product.price;/sum += l.product.price * l.qty;/' src/cart.ts
c "Multiply line price by quantity" "Minho Lee"
w test/cart.test.ts <<'EOF'
import { total } from "../src/cart";
import { products } from "../src/catalog";

test("total counts quantity", () => {
  expect(total([{ product: products[0], qty: 3 }])).toBe(54);
});
EOF
c "Test cart total with quantities" "Minho Lee"
git switch -q main
w src/catalog.ts <<'EOF'
export interface Product {
  id: string;
  name: string;
  price: number;
  stock: number;
}

export const products: Product[] = [
  { id: "mug", name: "Enamel mug", price: 18, stock: 40 },
  { id: "tote", name: "Canvas tote", price: 24, stock: 12 },
  { id: "cap", name: "Wool cap", price: 32, stock: 0 },
];
EOF
c "Track stock per product" "Sara Kim"
GIT_AUTHOR_DATE="$(date -v-26d +%FT%T)" GIT_COMMITTER_DATE="$(date -v-26d +%FT%T)" git merge -q --no-ff fix/cart-total -m "Merge branch 'fix/cart-total'"
n=$((n+1))

w src/catalog-view.ts <<'EOF'
import { products } from "./catalog";
import { money } from "./format";

export function catalogView(): string {
  return products
    .map((p) => `<li>${p.name} <b>${money(p.price)}</b>${p.stock ? "" : " — sold out"}</li>`)
    .join("");
}
EOF
c "Show sold-out products in the catalog"
git tag v0.2.0

# feature/checkout: ready to merge
git switch -q -c feature/checkout
w src/checkout.ts <<'EOF'
import { Line, total } from "./cart";
import { withTax } from "./pricing";

export interface Order {
  lines: Line[];
  amount: number;
}

export function checkout(lines: Line[]): Order {
  if (lines.length === 0) throw new Error("cart is empty");
  return { lines, amount: withTax(total(lines)) };
}
EOF
c "Add checkout that builds an order" "Sara Kim"
w src/checkout-view.ts <<'EOF'
import { Order } from "./checkout";
import { money } from "./format";

export function receipt(order: Order): string {
  return `<p>Paid ${money(order.amount)} for ${order.lines.length} items</p>`;
}
EOF
c "Show a receipt after checkout" "Sara Kim"
w test/checkout.test.ts <<'EOF'
import { checkout } from "../src/checkout";

test("empty cart cannot check out", () => {
  expect(() => checkout([])).toThrow("cart is empty");
});
EOF
c "Test empty-cart checkout" "Sara Kim"

git switch -q main
w src/header.ts <<'EOF'
import { money } from "./format";

export function header(count: number, amount: number): string {
  return `<header><a href="/">shopfront</a><span>cart (${count}) · ${money(amount)}</span></header>`;
}
EOF
c "Show the cart amount in the header" "Minho Lee"

# feature/search and feature/dark-mode branch off here
git branch feature/search
git branch feature/dark-mode
git branch feature/pricing

w src/catalog-view.ts <<'EOF'
import { products } from "./catalog";
import { money } from "./format";

export function catalogView(): string {
  return products
    .map((p) => `<li class="product">${p.name} <b>${money(p.price)}</b>${p.stock ? "" : " — sold out"}</li>`)
    .join("");
}
EOF
c "Mark catalog items with a product class"
sed -i '' -e 's/0.08/0.1/' -e 's/return 6;/return subtotal > 30 ? 4 : 8;/' src/pricing.ts
c "Raise tax rate to 10%" "Sara Kim"
w package.json <<'EOF'
{
  "name": "shopfront",
  "version": "0.3.0",
  "scripts": { "dev": "vite", "build": "vite build", "test": "vitest" }
}
EOF
c "Release 0.3.0"
git tag v0.3.0

# search branch commits
git switch -q feature/search
w src/search.ts <<'EOF'
import { products, Product } from "./catalog";

export function search(q: string): Product[] {
  const needle = q.trim().toLowerCase();
  return products.filter((p) => p.name.toLowerCase().includes(needle));
}
EOF
c "Add product search" "Minho Lee"
# pricing branch: conflicting change
git switch -q feature/pricing
sed -i '' -e 's/0.08/0.075/' -e 's/return 6;/return 5;/' -e 's/  const cost = shipping(subtotal);/  const cost = lines.length ? shipping(subtotal) : 0;/' src/pricing.ts
c "Lower tax rate for the launch sale" "Sara Kim"
git switch -q main

# worktrees
W="$ROOT/shopfront-worktrees"
mkdir -p "$W"
git worktree add -q "$W/checkout" feature/checkout
git worktree add -q "$W/dark-mode" feature/dark-mode
git worktree add -q "$W/search" feature/search
git worktree add -q "$W/pricing" feature/pricing
git worktree add -q "$W/cart-total" fix/cart-total

# dark-mode: uncommitted edits, touching theme.css, header.ts, catalog-view.ts
cd "$W/dark-mode"
cat > src/theme.css <<'EOF'
:root {
  --bg: #ffffff;
  --fg: #1f2328;
  --accent: #5b5bd6;
}

@media (prefers-color-scheme: dark) {
  :root {
    --bg: #16171b;
    --fg: #e6e7ea;
    --accent: #8b95ff;
  }
}

body {
  background: var(--bg);
  color: var(--fg);
  font-family: system-ui, sans-serif;
}
EOF
sed -i '' 's/<header>/<header class="bar">/' src/header.ts
sed -i '' 's/<li>/<li class="card">/' src/catalog-view.ts

# search: uncommitted edits that share header.ts and catalog-view.ts with dark-mode
cd "$W/search"
cat > src/header.ts <<'EOF'
import { money } from "./format";

export function header(count: number, amount: number): string {
  return `<header><a href="/">shopfront</a><input type="search" placeholder="Search"><span>cart (${count}) · ${money(amount)}</span></header>`;
}
EOF
sed -i '' 's/export function catalogView(): string {/export function catalogView(filter = ""): string {/' src/catalog-view.ts
touch -t "$(date -v-20M +%Y%m%d%H%M)" src/header.ts src/catalog-view.ts

# pricing: merge main in, which conflicts on pricing.ts
cd "$W/pricing"
git merge -q main >/dev/null 2>&1 || true

# a remote that lacks the newest commits, so the toolbar has something to say
git init -q --bare "$ROOT/origin.git"
cd "$R"
git remote add origin "$ROOT/origin.git"
git push -q origin main~2:refs/heads/main
git branch -q --set-upstream-to=origin/main main

# main: some unstaged and staged work for the working-tree view
cd "$R"
cat > src/cart.ts <<'EOF'
import { Product } from "./catalog";

export interface Line {
  product: Product;
  qty: number;
}

export function total(lines: Line[]): number {
  return lines.reduce((sum, l) => sum + l.product.price * l.qty, 0);
}

export function count(lines: Line[]): number {
  return lines.reduce((n, l) => n + l.qty, 0);
}
EOF
cat >> README.md <<'EOF'

## Develop

    npm install
    npm run dev
EOF
git add README.md
echo "Done: $R"
