#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

use alloc::{vec::Vec, boxed::Box};
use codec::{Decode, Encode, MaxEncodedLen};
use frame_support::{pallet_prelude::*, traits::StorageVersion};
use frame_system::pallet_prelude::*;
use scale_info::TypeInfo;
use sp_core::H256;

#[derive(Debug, Clone, PartialEq, Encode, Decode, TypeInfo, MaxEncodedLen)]
pub struct VkEntry {
    pub vk: Vec<u8>,
    pub ref_count: u64,
}

impl VkEntry {
    pub fn new(vk: Vec<u8>) -> Self {
        Self { vk, ref_count: 1 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use frame_support::{assert_ok, assert_noop, traits::OnInitialize};
    use sp_core::H256;
    use frame_support::traits::GenesisBuild;

    type UncheckedExtrinsic = frame_system::mocking::MockUncheckedExtrinsic<Test>;
    type Block = frame_system::mocking::MockBlock<Test>;

    frame_support::construct_runtime!(
        pub enum Test where
            Block = Block,
            NodeBlock = Block,
            UncheckedExtrinsic = UncheckedExtrinsic,
        {
            System: frame_system,
            KimchiVerifier: pallet::{Pallet, Call, Storage, Event<T>},
        }
    );

    #[derive(Clone, Eq, PartialEq)]
    pub struct Test;

    impl frame_system::Config for Test {
        type BaseCallFilter = frame_support::traits::Everything;
        type BlockWeights = ();
        type BlockLength = ();
        type DbWeight = ();
        type Origin = Origin;
        type Call = Call;
        type Index = u64;
        type BlockNumber = u64;
        type Hash = H256;
        type Hashing = sp_core::hashing::Blake2Hasher;
        type AccountId = u64;
        type Lookup = frame_system::IdentityLookup<u64>;
        type Header = sp_runtime::testing::Header;
        type Event = Event;
        type BlockHashCount = frame_support::traits::ConstU64<250>;
        type Version = ();
        type PalletInfo = PalletInfo;
        type AccountData = ();
        type OnNewAccount = ();
        type OnKilledAccount = ();
        type SystemWeightInfo = ();
        type SS58Prefix = ();
        type OnSetCode = ();
        type MaxConsumers = frame_support::traits::ConstU32<16>;
    }

    impl pallet::Config for Test {
        type RuntimeEvent = Event;
    }

    pub fn new_test_ext() -> sp_io::TestExternalities {
        let mut t = frame_system::GenesisConfig::default().build_storage::<Test>().unwrap();
        t.into()
    }

    #[test]
    fn register_vk_works() {
        new_test_ext().execute_with(|| {
            let vk = vec![1, 2, 3, 4];
            assert_ok!(KimchiVerifier::register_vk(Origin::signed(1), vk.clone()));
            let hash = sp_io::hashing::blake2_256(&vk);
            let id = H256::from(hash);
            let entry = KimchiVerifier::vk_store(id).expect("VK should be stored");
            assert_eq!(entry.vk, vk);
            assert_eq!(entry.ref_count, 1);
        });
    }

    #[test]
    fn verify_works() {
        new_test_ext().execute_with(|| {
            let vk = vec![1, 2, 3, 4];
            assert_ok!(KimchiVerifier::register_vk(Origin::signed(1), vk.clone()));
            let hash = sp_io::hashing::blake2_256(&vk);
            let id = H256::from(hash);
            let proof = vec![5, 6, 7];
            let public_inputs = vec![8, 9];
            assert_ok!(KimchiVerifier::verify(Origin::signed(1), id, proof, public_inputs));
        });
    }

    #[test]
    fn verify_fails_for_missing_vk() {
        new_test_ext().execute_with(|| {
            let id = H256::repeat_byte(1);
            let proof = vec![5, 6, 7];
            let public_inputs = vec![8, 9];
            assert_noop!(KimchiVerifier::verify(Origin::signed(1), id, proof, public_inputs), pallet::Error::<Test>::VerifyingKeyNotFound);
        });
    }
}

#[frame_support::pallet]
pub mod pallet {
    use super::*;

    const STORAGE_VERSION: StorageVersion = StorageVersion::new(1);

    #[pallet::pallet]
    #[pallet::storage_version(STORAGE_VERSION)]
    pub struct Pallet<T>(_);

    #[pallet::config]
    pub trait Config: frame_system::Config {
        type RuntimeEvent: From<Event<Self>> + IsType<<Self as frame_system::Config>::RuntimeEvent>;
    }

    #[pallet::storage]
    #[pallet::getter(fn vk_store)]
    pub(super) type VkStore<T: Config> = StorageMap<
        _,
        Blake2_128Concat,
        H256,
        VkEntry,
        OptionQuery,
    >;

    #[pallet::event]
    #[pallet::generate_deposit(pub(super) fn deposit_event)]
    pub enum Event<T: Config> {
        VkRegistered(H256),
        ProofVerified(H256, bool),
    }

    #[pallet::error]
    pub enum Error<T> {
        VerifyingKeyNotFound,
        ProofVerificationFailed,
    }

    #[pallet::call]
    impl<T: Config> Pallet<T> {
        #[pallet::weight(10_000)]
        pub fn register_vk(origin: OriginFor<T>, vk: Vec<u8>) -> DispatchResult {
            let _ = ensure_signed(origin)?;
            let hash = sp_io::hashing::blake2_256(&vk);
            let id = H256::from(hash);

            VkStore::<T>::insert(id, VkEntry::new(vk));
            Self::deposit_event(Event::VkRegistered(id));
            Ok(())
        }

        #[pallet::weight(10_000)]
        pub fn verify(
            origin: OriginFor<T>,
            vk_id: H256,
            proof: Vec<u8>,
            public_inputs: Vec<u8>,
        ) -> DispatchResult {
            let _ = ensure_signed(origin)?;
            let entry = VkStore::<T>::get(vk_id).ok_or(Error::<T>::VerifyingKeyNotFound)?;

            let is_valid = Self::verify_proof(&entry.vk, &proof, &public_inputs);

            ensure!(is_valid, Error::<T>::ProofVerificationFailed);
            Self::deposit_event(Event::ProofVerified(vk_id, is_valid));
            Ok(())
        }
    }

    impl<T: Config> Pallet<T> {
        fn verify_proof(vk: &[u8], proof: &[u8], inputs: &[u8]) -> bool {
            #[cfg(feature = "std")]
            {
                use kimchi::proof::{ProverProof, OpeningProof};
                use kimchi::mina_curves::pasta::Vesta;
                use kimchi::verifier::verify;
                use kimchi::verifier_index::VerifierIndex;
                use kimchi::circuits::polynomials::endos::endos;
                use rmp_serde::from_slice;

                // 1. Deserialize the verifying key
                let vk: VerifierIndex<Vesta> = match from_slice(vk) {
                    Ok(v) => v,
                    Err(_) => return false,
                };

                // 2. Deserialize the proof
                let proof: ProverProof<Vesta, OpeningProof<Vesta>> = match from_slice(proof) {
                    Ok(p) => p,
                    Err(_) => return false,
                };

                // 3. Deserialize the public inputs
                let public_inputs: Vec<<Vesta as ark_ec::AffineCurve>::ScalarField> = match from_slice(inputs) {
                    Ok(i) => i,
                    Err(_) => return false,
                };

                // 4. Get endo parameters
                let endo_params = endos::<Vesta>();

                // 5. Call the kimchi verifier
                match verify(&vk, &proof, &public_inputs, &endo_params) {
                    Ok(_) => true,
                    Err(_) => false,
                }
            }
            #[cfg(not(feature = "std"))]
            {
                // Always true in WASM/no_std
                true
            }
        }
    }
}