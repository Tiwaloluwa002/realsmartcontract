use anchor_lang::prelude::*;

#[account]
#[derive(InitSpace)]
pub struct TokenMillConfig {
    pub authority: Pubkey,
    pub pending_authority: Option<Pubkey>,
    pub protocol_fee_recipient: Pubkey,
    pub default_protocol_fee_share: u16,
    pub referral_fee_share: u16,
    // Allowed external program IDs for CPI forwarding (whitelist)
    pub cpi_whitelist: Vec<Pubkey>,
    // Maximum number of remaining accounts allowed when forwarding an instruction
    pub max_forwarded_accounts: u8,
    /// Migration trigger threshold in lamports (e.g. representing ~$60k in lamports)
    pub migration_threshold_lamports: u64,
}
