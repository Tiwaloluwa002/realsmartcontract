use anchor_lang::prelude::*;

// Token-balance-based discount tiers (thresholds in base-token units)
// Adjust these thresholds as needed; these represent wallet token balance tiers.
const TIER_THRESHOLDS_TOKENS: [u64; 3] = [100u64, 1000u64, 5000u64];
// Corresponding discounts in basis points (parts per 10_000)
const TIER_DISCOUNTS_BP: [u128; 4] = [0u128, 1_000u128, 2_500u128, 5_000u128];

pub fn compute_discount_bp(token_balance: u64) -> u128 {
    if token_balance >= TIER_THRESHOLDS_TOKENS[2] {
        return TIER_DISCOUNTS_BP[3];
    }
    if token_balance >= TIER_THRESHOLDS_TOKENS[1] {
        return TIER_DISCOUNTS_BP[2];
    }
    if token_balance >= TIER_THRESHOLDS_TOKENS[0] {
        return TIER_DISCOUNTS_BP[1];
    }
    TIER_DISCOUNTS_BP[0]
}
