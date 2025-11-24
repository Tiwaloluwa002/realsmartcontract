import * as anchor from "@project-serum/anchor";
import { PublicKey, TransactionInstruction } from "@solana/web3.js";
import {
  txInstructionToForwardPayload,
  accountMetasToRemainingAccounts,
  buildRaydiumSwapInstruction,
} from "../helpers/raydiumCpis";

async function main() {
  const provider = anchor.AnchorProvider.env();
  anchor.setProvider(provider);

  const idl = await anchor.Program.fetchIdl(
    new PublicKey("REPLACE_WITH_YOUR_PROGRAM_ID"),
    provider
  );
  if (!idl) {
    console.error("Failed to fetch IDL");
    return;
  }
  const program = new anchor.Program(
    idl as any,
    new PublicKey("REPLACE_WITH_YOUR_PROGRAM_ID"),
    provider
  );

  // Build Raydium swap instruction (must be adapted to your pool)
  const poolKeys = {
    /* fill pool keys */
  };
  const owner = provider.wallet.publicKey;
  const userSource = new PublicKey("REPLACE_USER_SOURCE_ATA");
  const marketTokenVault = new PublicKey("REPLACE_MARKET_VAULT_ATA");

  const raydiumInstr: TransactionInstruction =
    await buildRaydiumSwapInstruction({
      poolKeys,
      userSource,
      userDestination: marketTokenVault,
      owner,
    });

  const {
    programId: externalProgramId,
    data,
    accountMetas,
  } = txInstructionToForwardPayload(raydiumInstr);
  const remainingAccounts = accountMetasToRemainingAccounts(accountMetas);

  const market = new PublicKey("REPLACE_MARKET_PUBKEY");
  const config = new PublicKey("REPLACE_CONFIG_PUBKEY");
  const reflectionState = new PublicKey("REPLACE_REFLECTION_STATE_PUBKEY");
  const buybackState = new PublicKey("REPLACE_BUYBACK_STATE_PUBKEY");
  const payer = provider.wallet.publicKey;

  // call the program RPC: execute_buyback_and_settle
  await program.rpc.executeBuybackAndSettle(
    1_000_000_000, // lamports to spend (example: 1 SOL)
    Array.from(data), // swap_ix
    {
      accounts: {
        market,
        config,
        reflectionState,
        buybackState,
        marketTokenVault: marketTokenVault,
        payer,
        externalProgram: externalProgramId,
        tokenProgram: anchor.web3.TOKEN_PROGRAM_ID,
        systemProgram: anchor.web3.SystemProgram.programId,
      },
      remainingAccounts,
    }
  );

  console.log("execute_buyback_and_settle invoked");
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
