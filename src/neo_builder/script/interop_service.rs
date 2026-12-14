use strum::IntoEnumIterator;
use strum_macros::{Display, EnumIter, EnumString, IntoStaticStr};

#[derive(EnumString, EnumIter, Display, IntoStaticStr, Copy, Clone, PartialEq, Eq)]
pub enum InteropService {
	#[strum(serialize = "System.Crypto.CheckSig")]
	SystemCryptoCheckSig,
	#[strum(serialize = "System.Crypto.CheckMultisig")]
	SystemCryptoCheckMultiSig,
	#[strum(serialize = "System.Contract.Call")]
	SystemContractCall,
	#[strum(serialize = "System.Contract.CallNative")]
	SystemContractCallNative,
	#[strum(serialize = "System.Contract.GetCallFlags")]
	SystemContractGetCallFlags,
	#[strum(serialize = "System.Contract.CreateStandardAccount")]
	SystemContractCreateStandardAccount,
	#[strum(serialize = "System.Contract.CreateMultiSigAccount")]
	SystemContractCreateMultiSigAccount,
	#[strum(serialize = "System.Contract.NativeOnPersist")]
	SystemContractNativeOnPersist,
	#[strum(serialize = "System.Contract.NativePostPersist")]
	SystemContractNativePostPersist,
	#[strum(serialize = "System.Iterator.Next")]
	SystemIteratorNext,
	#[strum(serialize = "System.Iterator.Value")]
	SystemIteratorValue,
	#[strum(serialize = "System.Runtime.Platform")]
	SystemRuntimePlatform,
	#[strum(serialize = "System.Runtime.GetTrigger")]
	SystemRuntimeGetTrigger,
	#[strum(serialize = "System.Runtime.GetTime")]
	SystemRuntimeGetTime,
	#[strum(serialize = "System.Runtime.GetScriptContainer")]
	SystemRuntimeGetScriptContainer,
	#[strum(serialize = "System.Runtime.GetExecutingScriptHash")]
	SystemRuntimeGetExecutingScriptHash,
	#[strum(serialize = "System.Runtime.GetCallingScriptHash")]
	SystemRuntimeGetCallingScriptHash,
	#[strum(serialize = "System.Runtime.GetEntryScriptHash")]
	SystemRuntimeGetEntryScriptHash,
	#[strum(serialize = "System.Runtime.CheckWitness")]
	SystemRuntimeCheckWitness,
	#[strum(serialize = "System.Runtime.GetInvocationCounter")]
	SystemRuntimeGetInvocationCounter,
	#[strum(serialize = "System.Runtime.Log")]
	SystemRuntimeLog,
	#[strum(serialize = "System.Runtime.Notify")]
	SystemRuntimeNotify,
	#[strum(serialize = "System.Runtime.GetNotifications")]
	SystemRuntimeGetNotifications,
	#[strum(serialize = "System.Runtime.GasLeft")]
	SystemRuntimeGasLeft,
	#[strum(serialize = "System.Runtime.BurnGas")]
	SystemRuntimeBurnGas,
	#[strum(serialize = "System.Runtime.GetNetwork")]
	SystemRuntimeGetNetwork,
	#[strum(serialize = "System.Runtime.GetRandom")]
	SystemRuntimeGetRandom,
	#[strum(serialize = "System.Storage.GetContext")]
	SystemStorageGetContext,
	#[strum(serialize = "System.Storage.GetReadOnlyContext")]
	SystemStorageGetReadOnlyContext,
	#[strum(serialize = "System.Storage.AsReadOnly")]
	SystemStorageAsReadOnly,
	#[strum(serialize = "System.Storage.Get")]
	SystemStorageGet,
	#[strum(serialize = "System.Storage.Find")]
	SystemStorageFind,
	#[strum(serialize = "System.Storage.Put")]
	SystemStoragePut,
	#[strum(serialize = "System.Storage.Delete")]
	SystemStorageDelete,
}

impl InteropService {
	/// Returns the canonical static string name of this interop service.
	pub fn as_str(&self) -> &'static str {
		(*self).into()
	}

	/// Returns the 32-bit little-endian interop hash integer.
	pub fn hash_u32(&self) -> u32 {
		neo3_vm::interop_hash(self.as_str())
	}

	/// Returns the 4-byte syscall hash (hex-encoded) for this service.
	///
	/// The digest algorithm is the node's `neo3_vm::interop_hash` so the SDK
	/// and the VM agree on a single source of truth; the value is the first
	/// four SHA-256 digest bytes in little-endian order, matching C#
	/// `InteropService.ComputeHash` and the known-hash table used by the VM.
	pub fn hash_bytes(&self) -> [u8; 4] {
		self.hash_u32().to_le_bytes()
	}

	/// Hexadecimal spelling of the four syscall bytes.
	pub fn hash(&self) -> String {
		hex::encode(self.hash_bytes())
	}

	pub fn from_hash(hash: String) -> Option<InteropService> {
		InteropService::iter().find(|service| service.hash() == hash)
	}
}
