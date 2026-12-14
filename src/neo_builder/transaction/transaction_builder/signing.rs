use super::super::witness::{
	checked_multi_sig_parameters, checked_multi_sig_witness, contract_witness, single_sig_witness,
};
use super::{SigningPlan, TransactionBuilder};
use crate::neo_builder::{
	BuilderError, TransactionError,
	transaction::{Signer, SignerTrait, SignerType, Transaction, Witness},
};
use crate::{
	neo_clients::{APITrait, JsonRpcProvider, RpcClient},
	neo_crypto::{KeyPairExt, Secp256r1PublicKey, Secp256r1Signature},
	neo_protocol::{Account, AccountTrait},
};

impl<'a, P: JsonRpcProvider + 'static> SigningPlan<'a, P> {
	pub(crate) fn valid_until_block(mut self, block: u32) -> Result<Self, TransactionError> {
		self.builder = self.builder.valid_until_block(block)?;
		Ok(self)
	}

	// Resolve the signing network before pricing so the first transaction
	// uses the node's actual validity limit. The SDK resolves it with expiry.
	async fn sign(self, transfer: bool) -> Result<Transaction<'a, P>, BuilderError> {
		let magic = self.client.network().await.map_err(TransactionError::from)?;
		self.sign_with_checks(magic, transfer, |_, _| Ok(())).await
	}

	pub(crate) async fn sign_with_checks(
		mut self,
		magic: u32,
		require_transfer_success: bool,
		check_fees: impl FnOnce(i64, i64) -> Result<(), BuilderError>,
	) -> Result<Transaction<'a, P>, BuilderError> {
		let multi_sig_signatures_snapshot = std::mem::take(&mut self.builder.multi_sig_signatures);

		let client = self.client;
		let mut unsigned_tx =
			self.builder.build_validated_tx(client, require_transfer_success).await?;
		check_fees(unsigned_tx.sys_fee, unsigned_tx.net_fee)?;
		let tx_bytes = unsigned_tx.get_hash_data_for_network(magic)?;

		for signer in &unsigned_tx.signers {
			let witness = match signer {
				Signer::AccountSigner(signer) if signer.account().is_multi_sig() => {
					let collected = multi_sig_signatures_snapshot
						.get(signer.get_signer_hash())
						.map(Vec::as_slice)
						.unwrap_or_default();
					TransactionBuilder::<P>::create_multi_sig_witness_for_account(
						signer.account(),
						collected,
						&tx_bytes,
					)?
				},
				Signer::AccountSigner(signer) => {
					let key = TransactionBuilder::<P>::signing_key(signer.account())?;
					single_sig_witness(&tx_bytes, key)?
				},
				Signer::ContractSigner(signer) => contract_witness(signer.verify_params())?,
				Signer::TransactionSigner(_) => {
					return Err(BuilderError::SignerConfiguration(
						"A transaction signer has no local account".into(),
					));
				},
			};
			unsigned_tx.witnesses.push(witness);
		}
		unsigned_tx.refresh_signed_size()?;
		Ok(unsigned_tx)
	}
}

impl<'a, P: JsonRpcProvider + 'static> TransactionBuilder<'a, P> {
	fn signing_key(account: &Account) -> Result<&crate::neo_crypto::KeyPair, BuilderError> {
		account.key_pair().as_ref().ok_or_else(|| {
			BuilderError::InvalidConfiguration(format!(
				"Cannot create transaction signature because account {} does not hold a private key.",
				account.get_address()
			))
		})
	}

	pub(super) fn is_account_signer(signer: &Signer) -> bool {
		signer.get_type() == SignerType::AccountSigner
	}

	// The account hash commits to the original script. Rebuilding it from
	// sorted keys can change the identity of an imported account.
	pub(super) fn create_multi_sig_witness_for_account(
		account: &Account,
		collected: &[(Secp256r1PublicKey, Secp256r1Signature)],
		message: &[u8],
	) -> Result<Witness, BuilderError> {
		let script = account.verification_script().as_ref().ok_or_else(|| {
			BuilderError::SignerConfiguration("Multi-sig account has no verification script".into())
		})?;
		checked_multi_sig_witness(
			script,
			account.get_script_hash(),
			Some(account),
			collected,
			message,
		)
	}

	/// Signs the transaction with the provided signers.
	///
	/// This method creates an unsigned transaction, signs it with the appropriate signers,
	/// and returns the signed transaction. For account signers, it uses the account's private key
	/// to create a signature. For contract signers, it creates a contract witness.
	///
	/// # Returns
	///
	/// A `Result` containing the signed `Transaction` if successful,
	/// or a `BuilderError` if an error occurs during signing.
	///
	/// # Errors
	///
	/// Returns an error if:
	/// - The transaction cannot be built (see `get_unsigned_tx`)
	/// - A multi-signature account lacks enough valid signatures for this transaction
	/// - A signing account is locked, lacks its private key or has a mismatched key
	/// - Witness creation fails
	///
	/// # Examples
	///
	/// ```no_run
	/// use neo3::neo_builder::{TransactionBuilder, ScriptBuilder, ScriptBuilderExt, AccountSigner};
	/// use neo3::neo_clients::{HttpProvider, RpcClient};
	/// use neo3::neo_protocol::{Account, AccountTrait};
	/// use neo3::neo_types::{ContractParameter, ContractParameterExt};
	/// use std::str::FromStr;
	/// use neo3::neo_clients::APITrait;
	///
	/// #[tokio::main]
	/// async fn main() -> Result<(), Box<dyn std::error::Error>> {
	///     let provider = HttpProvider::new(neo3::sdk::Network::TestNet.rpc_url())?;
	///     let client = RpcClient::new(provider);
	///     
	///     // Create an account for signing
	///     let account = Account::from_wif("YOUR_WIF_HERE")?;
	///     
	///     // Create a proper contract invocation script
	///     let contract_hash = neo3::neo_types::ScriptHash::from_str("0xd2a4cff31913016155e38e474a2c06d08be276cf")?; // GAS
	///     let from_address = account.get_script_hash();
	///     let to_address = neo3::neo_types::ScriptHash::from_str("0x0000000000000000000000000000000000000000")?;
	///     let amount = 1_000_000i64;
	///     let mut script_builder = ScriptBuilder::new();
	///     script_builder.contract_call(
	///         &contract_hash,
	///         "transfer",
	///         &[
	///             ContractParameter::h160(&from_address),
	///             ContractParameter::h160(&to_address),
	///             ContractParameter::integer(amount.into()),
	///             ContractParameter::any()
	///         ],
	///         None
	///     )?;
	///     let script = script_builder.to_bytes();
	///     
	///     // Create and configure the transaction
	///     let tx_builder = TransactionBuilder::with_client(&client);
	///     let tx_builder = tx_builder.extend_script(script);
	///     let account_signer = AccountSigner::called_by_entry(&account)?;
	///     let tx_builder = tx_builder.set_signers(vec![account_signer.into()])?;
	///     // The builder computes the validity window from the node's block count and limit.
	///
	///     // Sign the transaction
	///     let mut signed_tx = tx_builder.sign().await?;
	///     
	///     // Send the transaction to the network
	///     let tx_response = signed_tx.send_tx().await?;
	///     println!("Transaction sent: {:?}", tx_response);
	///     
	///     Ok(())
	/// }
	/// ```
	pub async fn sign(self) -> Result<Transaction<'a, P>, BuilderError> {
		self.prepare_signing()?.sign(false).await
	}

	/// Sign a single NEP-11 or NEP-17 transfer only if the fee simulation
	/// halts cleanly with exactly one Boolean true. This reuses the fee
	/// quote's invocation and takes precedence over generic fault settings.
	/// Use [Self::sign] for scripts that consume the return value or batch calls.
	pub async fn sign_transfer(self) -> Result<Transaction<'a, P>, BuilderError> {
		self.prepare_signing()?.sign(true).await
	}

	/// Check whether local signing can proceed without making RPC requests.
	///
	/// Includes [Self::validate], local account availability, script identity
	/// and multi-signature participant counts. Collected signatures are verified
	/// against the final transaction only after fees and expiry are known.
	/// Use [Self::validate] for read-only estimation and unsigned transactions.
	pub fn validate_for_signing(&self) -> Result<(), BuilderError> {
		self.signing_client().map(|_| ())
	}

	fn signing_client(&self) -> Result<&'a RpcClient<P>, BuilderError> {
		let client = self.validated_client()?;
		for signer in &self.signers {
			let account = match signer {
				Signer::ContractSigner(_) => continue,
				Signer::TransactionSigner(_) => return Err(BuilderError::SignerConfiguration(
					"A transaction signer has no local account. Attach an account or collect witnesses offline.".into(),
				)),
				Signer::AccountSigner(signer) => signer.account(),
			};
			if account.is_locked {
				return Err(BuilderError::SignerConfiguration("Signing account is locked".into()));
			}
			let hash = account.get_script_hash();
			if account.is_multi_sig() {
				let script = account.verification_script().as_ref().ok_or_else(|| {
					BuilderError::SignerConfiguration(
						"Multi-sig account has no verification script".into(),
					)
				})?;
				let (threshold, keys) = checked_multi_sig_parameters(script, hash, Some(account))?;
				let submitted =
					self.multi_sig_signatures.get(&hash).map(Vec::as_slice).unwrap_or_default();
				// Count distinct members of the script. Multiple submissions by
				// the same participant can only cover one slot.
				let present = keys
					.iter()
					.filter(|key| submitted.iter().any(|(k, _)| k == *key))
					.take(threshold)
					.count();
				if present < threshold {
					return Err(BuilderError::SignerConfiguration(format!(
						"Multi-sig witness requires {threshold} signatures but only {present} distinct participants submitted signatures."
					)));
				}
			} else {
				if KeyPairExt::get_script_hash(Self::signing_key(account)?) != hash {
					return Err(BuilderError::SignerConfiguration(
						"Signing key does not match the account".into(),
					));
				}
				if account
					.verification_script()
					.as_ref()
					.is_some_and(|script| script.hash() != hash)
				{
					return Err(BuilderError::SignerConfiguration(
						"Verification script does not match the signing account".into(),
					));
				}
			}
		}
		Ok(client)
	}

	pub(crate) fn prepare_signing(self) -> Result<SigningPlan<'a, P>, BuilderError> {
		let client = self.signing_client()?;
		Ok(SigningPlan { builder: self, client })
	}
}
