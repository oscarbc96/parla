//! A thin wrapper over `openmls` for the call group (design doc section 5): one group per
//! call, one leaf per device, basic credentials with Ed25519 keys, the ratchet tree in the
//! Welcome, handshake messages as private messages, and commits that always carry a path.
//!
//! Commit flow (section 5.4): `commit_*` stages a commit and returns its bytes; after the
//! server accepts it (`204`) call [`CallGroup::confirm_commit`], after `409` call
//! [`CallGroup::discard_commit`], then apply the winning commit with
//! [`CallGroup::process_commit`]. After every epoch change, take
//! [`CallGroup::epoch_keys`] for the media and re-run the roster check.
//!
//! The group's secrets live in the in-memory storage of `openmls_rust_crypto`, owned by the
//! [`CallGroup`] and dropped with it.

use ed25519_dalek::SigningKey;
use openmls::prelude::tls_codec::Deserialize as _;
use openmls::prelude::*;
use openmls_basic_credential::SignatureKeyPair;
use openmls_rust_crypto::OpenMlsRustCrypto;
use zeroize::Zeroizing;

use crate::error::MlsError;
use crate::identity::{Identity, RosterLeaf};
use crate::keys::EpochKeys;
use crate::safety::{SafetyCode, safety_code};
use crate::suite::{MLS_CIPHERSUITE, SFRAME_SUITE};

/// The private-use group context extension `parla_call` (design doc section 5.2): the
/// organisation, the call and the server, checked by every joiner.
pub const PARLA_CALL_EXTENSION: u16 = 0xF0C1;

/// The exporter label of RFC 9605 section 5.2.
pub const SFRAME_EXPORTER_LABEL: &str = "SFrame 1.0 Base Key";

fn lib<E: std::fmt::Debug>(e: E) -> MlsError {
    MlsError::Library(format!("{e:?}"))
}

fn invalid<E: std::fmt::Debug>(e: E) -> MlsError {
    MlsError::Invalid(format!("{e:?}"))
}

/// A device's long-lived call identity key (design doc section 7.1), Ed25519. The private
/// half belongs in the platform keychain; it is zeroised in memory on drop.
pub struct DeviceKey {
    signing: SigningKey,
}

impl DeviceKey {
    /// A new random key from the operating system (or the browser) random source.
    pub fn generate() -> Result<Self, MlsError> {
        let seed = Zeroizing::new(
            OpenMlsRustCrypto::default()
                .rand()
                .random_array::<32>()
                .map_err(lib)?,
        );
        Ok(DeviceKey {
            signing: SigningKey::from_bytes(&seed),
        })
    }

    /// The key stored with [`DeviceKey::private_bytes`].
    pub fn from_private_bytes(private: &[u8; 32]) -> Result<Self, MlsError> {
        Ok(DeviceKey {
            signing: SigningKey::from_bytes(private),
        })
    }

    /// The 32-byte seed to keep in the keychain.
    pub fn private_bytes(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(self.signing.to_bytes())
    }

    /// The public key the device registers (`PUT /v1/devices/current/call-identity`).
    pub fn public_key(&self) -> [u8; 32] {
        self.signing.verifying_key().to_bytes()
    }

    fn signer(&self) -> SignatureKeyPair {
        let seed = Zeroizing::new(self.signing.to_bytes());
        SignatureKeyPair::from_raw(
            MLS_CIPHERSUITE.signature_algorithm(),
            seed.to_vec(),
            self.public_key().to_vec(),
        )
    }
}

impl std::fmt::Debug for DeviceKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceKey")
            .field("public", &self.public_key())
            .finish_non_exhaustive()
    }
}

/// A fresh random group id (sixteen bytes), from the same random source as
/// [`DeviceKey::generate`]: what a device claims when it replaces a call's orphaned group.
pub fn random_group_id() -> Result<[u8; 16], MlsError> {
    OpenMlsRustCrypto::default()
        .rand()
        .random_array::<16>()
        .map_err(lib)
}

/// The content of the `parla_call` extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallContext {
    /// The organisation id.
    pub org_id: String,
    /// The call id.
    pub call_id: String,
    /// The server's public URL.
    pub server_url: String,
}

impl CallContext {
    /// Three fields, each a `u16` big-endian length then UTF-8.
    fn encode(&self) -> Result<Vec<u8>, MlsError> {
        let mut out = Vec::new();
        for field in [&self.org_id, &self.call_id, &self.server_url] {
            let len = u16::try_from(field.len())
                .map_err(|_| MlsError::WrongGroup("context field too long"))?;
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(field.as_bytes());
        }
        Ok(out)
    }

    /// The inverse of [`CallContext::encode`]; `None` unless the bytes are exactly three
    /// fields.
    fn decode(mut bytes: &[u8]) -> Option<Self> {
        let mut field = || -> Option<String> {
            let len = usize::from(u16::from_be_bytes(bytes.get(..2)?.try_into().ok()?));
            let value = std::str::from_utf8(bytes.get(2..2 + len)?).ok()?.to_owned();
            bytes = &bytes[2 + len..];
            Some(value)
        };
        let (org_id, call_id, server_url) = (field()?, field()?, field()?);
        bytes.is_empty().then_some(CallContext {
            org_id,
            call_id,
            server_url,
        })
    }

    fn extension(&self) -> Result<Extension, MlsError> {
        Ok(Extension::Unknown(
            PARLA_CALL_EXTENSION,
            UnknownExtension(self.encode()?),
        ))
    }
}

fn capabilities() -> Capabilities {
    Capabilities::new(
        None,
        Some(&[MLS_CIPHERSUITE]),
        Some(&[ExtensionType::Unknown(PARLA_CALL_EXTENSION)]),
        None,
        Some(&[CredentialType::Basic]),
    )
}

fn join_config() -> MlsGroupJoinConfig {
    MlsGroupJoinConfig::builder()
        .use_ratchet_tree_extension(true)
        .wire_format_policy(PURE_CIPHERTEXT_WIRE_FORMAT_POLICY)
        .build()
}

fn credential(identity: &Identity, device: &DeviceKey) -> CredentialWithKey {
    CredentialWithKey {
        credential: BasicCredential::new(identity.to_bytes()).into(),
        signature_key: device.public_key().to_vec().into(),
    }
}

fn identity_of(credential: &Credential) -> Result<Identity, MlsError> {
    let basic = BasicCredential::try_from(credential.clone()).map_err(invalid)?;
    Ok(Identity::parse(basic.identity())?)
}

/// What a joiner checks in the group's `parla_call` extension.
enum ContextCheck<'a> {
    /// A member device: every field.
    Exact(&'a CallContext),
    /// A guest, which knows the call and its own server but not the organisation.
    Guest {
        call_id: &'a str,
        server_url: &'a str,
    },
}

fn check_context(
    extensions: &Extensions<GroupContext>,
    expected: &ContextCheck<'_>,
) -> Result<(), MlsError> {
    let Some(UnknownExtension(bytes)) = extensions.unknown(PARLA_CALL_EXTENSION) else {
        return Err(MlsError::WrongGroup("no parla_call extension"));
    };
    let ok = match expected {
        ContextCheck::Exact(context) => *bytes == context.encode()?,
        ContextCheck::Guest {
            call_id,
            server_url,
        } => CallContext::decode(bytes)
            .is_some_and(|c| c.call_id == *call_id && c.server_url == *server_url),
    };
    if ok {
        Ok(())
    } else {
        Err(MlsError::WrongGroup(
            "parla_call extension names another call",
        ))
    }
}

/// A device that has made a key package and waits for its Welcome. The key package's
/// private keys stay in this value's storage.
pub struct PendingJoin {
    provider: OpenMlsRustCrypto,
    signer: SignatureKeyPair,
    identity: Identity,
    /// The key package's reference, to tell whether a refused Welcome used it up.
    key_package: KeyPackageRef,
}

impl std::fmt::Debug for PendingJoin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingJoin")
            .field("identity", &self.identity)
            .finish_non_exhaustive()
    }
}

/// A Welcome a guest did not join from ([`PendingJoin::join_as_guest`]).
#[derive(Debug)]
pub struct WelcomeRefused {
    /// Why.
    pub error: MlsError,
    /// The waiting state, when its key package is still unused (the Welcome was for
    /// someone else, did not parse, or named it but did not open): it can take another
    /// Welcome. `None` when the Welcome named this key package, opened, and was refused
    /// after that: its private keys are gone with it.
    pub pending: Option<PendingJoin>,
    /// Whether the Welcome had a secret for this key package.
    pub named: bool,
}

impl PendingJoin {
    /// A fresh key package for `identity`, signed with the device's call identity key.
    /// Returns the waiting state and the serialised `KeyPackage` message to send.
    pub fn new(device: &DeviceKey, identity: Identity) -> Result<(Self, Vec<u8>), MlsError> {
        let provider = OpenMlsRustCrypto::default();
        let signer = device.signer();
        let bundle = KeyPackage::builder()
            .leaf_node_capabilities(capabilities())
            .build(
                MLS_CIPHERSUITE,
                &provider,
                &signer,
                credential(&identity, device),
            )
            .map_err(lib)?;
        let key_package = bundle
            .key_package()
            .hash_ref(provider.crypto())
            .map_err(lib)?;
        let bytes = MlsMessageOut::from(bundle.key_package().clone())
            .to_bytes()
            .map_err(lib)?;
        Ok((
            PendingJoin {
                provider,
                signer,
                identity,
                key_package,
            },
            bytes,
        ))
    }

    /// Joins from a Welcome, checking it is for `group_id` and the call `context`, in our
    /// suite, and sent by a member device.
    pub fn join(
        self,
        welcome: &[u8],
        group_id: &[u8],
        context: &CallContext,
    ) -> Result<CallGroup, MlsError> {
        self.join_checking(welcome, group_id, &ContextCheck::Exact(context))
            .map_err(|e| e.1)
    }

    /// Joins from a Welcome like [`PendingJoin::join`], but a refusal gives the waiting
    /// state back while its key package is unused (the Welcome was for another key package
    /// or did not parse), so a device with several key packages out can try each. The
    /// state is `None` when the Welcome named this key package: it is spent.
    pub fn join_keeping(
        self,
        welcome: &[u8],
        group_id: &[u8],
        context: &CallContext,
    ) -> Result<CallGroup, Box<WelcomeRefused>> {
        self.join_checking(welcome, group_id, &ContextCheck::Exact(context))
            .map_err(|e| {
                let (pending, error, restored) = *e;
                let named = pending.named_in(welcome);
                let unused = !named || restored;
                Box::new(WelcomeRefused {
                    error,
                    pending: unused.then_some(pending),
                    named,
                })
            })
    }

    /// Joins as a guest (design doc section 7.5): the same checks as
    /// [`PendingJoin::join`], except that of the `parla_call` extension only the call id
    /// and the server URL are compared, since a guest has no way to learn the
    /// organisation id but from the server itself. Refused for a member identity. On a
    /// refusal the waiting state comes back while its key package is unused, so a
    /// Welcome meant for another device costs nothing.
    pub fn join_as_guest(
        self,
        welcome: &[u8],
        group_id: &[u8],
        call_id: &str,
        server_url: &str,
    ) -> Result<CallGroup, Box<WelcomeRefused>> {
        if !self.identity.is_guest() {
            return Err(Box::new(WelcomeRefused {
                error: MlsError::WrongGroup("a member checks the whole context"),
                pending: Some(self),
                named: false,
            }));
        }
        self.join_checking(
            welcome,
            group_id,
            &ContextCheck::Guest {
                call_id,
                server_url,
            },
        )
        .map_err(|e| {
            let (pending, error, restored) = *e;
            // openmls deletes the key package as soon as it stages a Welcome naming
            // it, whatever the checks after that say; a Welcome that did not even open
            // is given it back.
            let named = pending.named_in(welcome);
            let unused = !named || restored;
            Box::new(WelcomeRefused {
                error,
                pending: unused.then_some(pending),
                named,
            })
        })
    }

    /// Whether `welcome` is a Welcome with a secret for this key package.
    fn named_in(&self, welcome: &[u8]) -> bool {
        let Ok(message) = MlsMessageIn::tls_deserialize_exact(welcome) else {
            return false;
        };
        let MlsMessageBodyIn::Welcome(welcome) = message.extract() else {
            return false;
        };
        welcome
            .secrets()
            .iter()
            .any(|s| s.new_member() == self.key_package)
    }

    fn join_checking(
        self,
        welcome: &[u8],
        group_id: &[u8],
        context: &ContextCheck<'_>,
    ) -> Result<CallGroup, Box<(Self, MlsError, bool)>> {
        let mut restored = false;
        match self.try_join(welcome, group_id, context, &mut restored) {
            Ok(group) => Ok(CallGroup {
                provider: self.provider,
                group,
                signer: self.signer,
                identity: self.identity,
            }),
            Err(e) => Err(Box::new((self, e, restored))),
        }
    }

    fn try_join(
        &self,
        welcome: &[u8],
        group_id: &[u8],
        context: &ContextCheck<'_>,
        restored: &mut bool,
    ) -> Result<MlsGroup, MlsError> {
        let message = MlsMessageIn::tls_deserialize_exact(welcome).map_err(invalid)?;
        let MlsMessageBodyIn::Welcome(welcome) = message.extract() else {
            return Err(MlsError::Invalid("not a Welcome".into()));
        };
        if welcome.ciphersuite() != MLS_CIPHERSUITE {
            return Err(MlsError::WrongGroup("cipher suite"));
        }
        // openmls spends a key package the moment a Welcome names it. One that then does
        // not open (the secrets do not decrypt, the group info does not verify) is junk:
        // anyone can send it, so it must not cost the key package.
        let backup = self
            .provider
            .storage()
            .values
            .read()
            .ok()
            .map(|values| StorageBackup(values.clone()));
        let staged =
            match StagedWelcome::new_from_welcome(&self.provider, &join_config(), welcome, None) {
                Ok(staged) => staged,
                Err(e) => {
                    if let (Some(mut backup), Ok(mut values)) =
                        (backup, self.provider.storage().values.write())
                    {
                        let mut replaced =
                            std::mem::replace(&mut *values, std::mem::take(&mut backup.0));
                        zeroize_map(&mut replaced);
                        *restored = true;
                    }
                    return Err(invalid(e));
                }
            };
        let ctx = staged.group_context();
        if ctx.group_id().as_slice() != group_id {
            return Err(MlsError::WrongGroup("group id"));
        }
        if ctx.ciphersuite() != MLS_CIPHERSUITE {
            return Err(MlsError::WrongGroup("cipher suite"));
        }
        check_context(ctx.extensions(), context)?;
        let sender = staged.welcome_sender().map_err(invalid)?;
        if identity_of(sender.credential())?.is_guest() {
            return Err(MlsError::GuestCommit);
        }
        let group = staged.into_group(&self.provider).map_err(invalid)?;
        let own = group.own_leaf_node().ok_or(MlsError::Inactive)?;
        if identity_of(own.credential())? != self.identity {
            return Err(MlsError::WrongGroup("own leaf has another identity"));
        }
        Ok(group)
    }
}

/// A copy of the key store taken before a Welcome is tried: it holds private keys, so it is
/// wiped when dropped (restored or not).
struct StorageBackup(std::collections::HashMap<Vec<u8>, Vec<u8>>);

impl Drop for StorageBackup {
    fn drop(&mut self) {
        zeroize_map(&mut self.0);
    }
}

fn zeroize_map(map: &mut std::collections::HashMap<Vec<u8>, Vec<u8>>) {
    use zeroize::Zeroize;
    for (mut key, mut value) in map.drain() {
        key.zeroize();
        value.zeroize();
    }
}

/// A commit to post (`POST /calls/{id}/e2ee/commits`).
#[derive(Clone, Debug)]
pub struct Commit {
    /// The epoch the commit was made in, which the server compares and sets.
    pub epoch: u64,
    /// The serialised commit message.
    pub commit: Vec<u8>,
    /// The Welcome for added devices, if any.
    pub welcome: Option<Vec<u8>>,
}

/// What applying someone else's commit did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommitOutcome {
    /// The new epoch.
    pub epoch: u64,
    /// This device was removed; the group is inactive and its keys are gone.
    pub removed_self: bool,
}

/// This device's state in a call group.
pub struct CallGroup {
    provider: OpenMlsRustCrypto,
    group: MlsGroup,
    signer: SignatureKeyPair,
    identity: Identity,
}

impl CallGroup {
    /// Creates the group, epoch 0 with this device alone in it (`POST
    /// /calls/{id}/e2ee/group`). Guests never create groups.
    pub fn create(
        device: &DeviceKey,
        identity: Identity,
        group_id: &[u8],
        context: &CallContext,
    ) -> Result<Self, MlsError> {
        if identity.is_guest() {
            return Err(MlsError::GuestCommit);
        }
        let provider = OpenMlsRustCrypto::default();
        let signer = device.signer();
        let extensions = Extensions::from_vec(vec![
            context.extension()?,
            Extension::RequiredCapabilities(RequiredCapabilitiesExtension::new(
                &[ExtensionType::Unknown(PARLA_CALL_EXTENSION)],
                &[],
                &[CredentialType::Basic],
            )),
        ])
        .map_err(lib)?;
        let config = MlsGroupCreateConfig::builder()
            .ciphersuite(MLS_CIPHERSUITE)
            .use_ratchet_tree_extension(true)
            .wire_format_policy(PURE_CIPHERTEXT_WIRE_FORMAT_POLICY)
            .capabilities(capabilities())
            .with_group_context_extensions(extensions)
            .build();
        let group = MlsGroup::new_with_group_id(
            &provider,
            &signer,
            &config,
            GroupId::from_slice(group_id),
            credential(&identity, device),
        )
        .map_err(lib)?;
        Ok(CallGroup {
            provider,
            group,
            signer,
            identity,
        })
    }

    /// Parses and verifies a key package message (suite, signature, lifetime, Parla
    /// identity), returning its identity and signature key for the roster check.
    pub fn validate_key_package(bytes: &[u8]) -> Result<(Identity, Vec<u8>), MlsError> {
        let kp = parse_key_package(&OpenMlsRustCrypto::default(), bytes)?;
        let leaf = kp.leaf_node();
        // The group requires the `parla_call` extension of every leaf (section 5.2): a
        // package that does not list it cannot be added.
        if !leaf
            .capabilities()
            .extensions()
            .contains(&ExtensionType::Unknown(PARLA_CALL_EXTENSION))
        {
            return Err(MlsError::WrongGroup(
                "key package lacks the parla_call capability",
            ));
        }
        Ok((
            identity_of(leaf.credential())?,
            leaf.signature_key().as_slice().to_vec(),
        ))
    }

    fn ensure_can_commit(&self) -> Result<(), MlsError> {
        if self.identity.is_guest() {
            return Err(MlsError::GuestCommit);
        }
        if !self.group.is_active() {
            return Err(MlsError::Inactive);
        }
        if self.group.pending_commit().is_some() {
            return Err(MlsError::PendingCommit("a commit is already pending"));
        }
        Ok(())
    }

    fn staged(
        &self,
        epoch: u64,
        commit: MlsMessageOut,
        welcome: Option<MlsMessageOut>,
    ) -> Result<Commit, MlsError> {
        Ok(Commit {
            epoch,
            commit: commit.to_bytes().map_err(lib)?,
            welcome: welcome.map(|w| w.to_bytes()).transpose().map_err(lib)?,
        })
    }

    /// Stages a commit adding the devices of `key_packages`, with a path.
    pub fn commit_add(&mut self, key_packages: &[Vec<u8>]) -> Result<Commit, MlsError> {
        self.ensure_can_commit()?;
        let kps = key_packages
            .iter()
            .map(|b| {
                let kp = parse_key_package(&self.provider, b)?;
                identity_of(kp.leaf_node().credential())?;
                Ok(kp)
            })
            .collect::<Result<Vec<_>, MlsError>>()?;
        let epoch = self.epoch();
        let (commit, welcome, _) = self
            .group
            .add_members(&self.provider, &self.signer, &kps)
            .map_err(lib)?;
        self.staged(epoch, commit, Some(welcome))
    }

    /// Stages a commit removing `leaves`, with a path.
    pub fn commit_remove(&mut self, leaves: &[u32]) -> Result<Commit, MlsError> {
        self.ensure_can_commit()?;
        let indices: Vec<LeafNodeIndex> = leaves.iter().map(|l| LeafNodeIndex::new(*l)).collect();
        let epoch = self.epoch();
        let (commit, welcome, _) = self
            .group
            .remove_members(&self.provider, &self.signer, &indices)
            .map_err(lib)?;
        self.staged(epoch, commit, welcome)
    }

    /// Stages one commit that removes `removes` and adds the devices of `adds`, with a
    /// path: the committer's batch (design doc section 5.3), and the way a device that
    /// joined again (a new key package for an identity that still has a leaf) replaces
    /// its old leaf in a single epoch. Refused when there is nothing to change.
    pub fn commit_changes(
        &mut self,
        removes: &[u32],
        adds: &[Vec<u8>],
    ) -> Result<Commit, MlsError> {
        self.ensure_can_commit()?;
        if removes.is_empty() && adds.is_empty() {
            return Err(MlsError::Invalid("nothing to commit".into()));
        }
        let kps = adds
            .iter()
            .map(|b| {
                let kp = parse_key_package(&self.provider, b)?;
                identity_of(kp.leaf_node().credential())?;
                Ok(kp)
            })
            .collect::<Result<Vec<_>, MlsError>>()?;
        let epoch = self.epoch();
        let bundle = self
            .group
            .commit_builder()
            .propose_removals(removes.iter().map(|l| LeafNodeIndex::new(*l)))
            .propose_adds(kps)
            .force_self_update(true)
            .load_psks(self.provider.storage())
            .map_err(lib)?
            .build(
                self.provider.rand(),
                self.provider.crypto(),
                &self.signer,
                |_| true,
            )
            .map_err(lib)?
            .stage_commit(&self.provider)
            .map_err(lib)?;
        let welcome = bundle.to_welcome_msg();
        let (commit, _, _) = bundle.into_contents();
        self.staged(epoch, commit, welcome)
    }

    /// Stages an empty commit with a path, refreshing this device's leaf (the hourly
    /// re-key of design doc section 5.3).
    pub fn commit_update(&mut self) -> Result<Commit, MlsError> {
        self.ensure_can_commit()?;
        let epoch = self.epoch();
        let bundle = self
            .group
            .self_update(&self.provider, &self.signer, LeafNodeParameters::default())
            .map_err(lib)?;
        let welcome = bundle.to_welcome_msg();
        let (commit, _, _) = bundle.into_contents();
        self.staged(epoch, commit, welcome)
    }

    /// The server accepted the pending commit: move to its epoch.
    pub fn confirm_commit(&mut self) -> Result<(), MlsError> {
        if self.group.pending_commit().is_none() {
            return Err(MlsError::PendingCommit("no pending commit"));
        }
        self.group.merge_pending_commit(&self.provider).map_err(lib)
    }

    /// The server refused the pending commit (`409`): drop it.
    pub fn discard_commit(&mut self) -> Result<(), MlsError> {
        if self.group.pending_commit().is_none() {
            return Err(MlsError::PendingCommit("no pending commit"));
        }
        self.group
            .clear_pending_commit(self.provider.storage())
            .map_err(lib)
    }

    /// Applies a commit of another member device, delivered by the server. Anything else
    /// (application messages, standalone proposals, commits by a guest leaf) is refused.
    pub fn process_commit(&mut self, bytes: &[u8]) -> Result<CommitOutcome, MlsError> {
        if !self.group.is_active() {
            return Err(MlsError::Inactive);
        }
        let message = MlsMessageIn::tls_deserialize_exact(bytes).map_err(invalid)?;
        let protocol = message.try_into_protocol_message().map_err(invalid)?;
        if protocol.group_id() != self.group.group_id() {
            return Err(MlsError::WrongGroup("group id"));
        }
        let processed = self
            .group
            .process_message(&self.provider, protocol)
            .map_err(invalid)?;
        let Sender::Member(sender) = *processed.sender() else {
            return Err(MlsError::Invalid("commit from a non-member".into()));
        };
        let committer = self
            .group
            .member(sender)
            .ok_or_else(|| MlsError::Invalid("unknown committer".into()))?;
        if identity_of(committer)?.is_guest() {
            return Err(MlsError::GuestCommit);
        }
        let ProcessedMessageContent::StagedCommitMessage(staged) = processed.into_content() else {
            return Err(MlsError::Invalid("not a commit".into()));
        };
        let removed_self = staged.self_removed();
        self.group
            .merge_staged_commit(&self.provider, *staged)
            .map_err(lib)?;
        Ok(CommitOutcome {
            epoch: self.epoch(),
            removed_self,
        })
    }

    /// The current epoch.
    pub fn epoch(&self) -> u64 {
        self.group.epoch().as_u64()
    }

    /// The group id.
    pub fn group_id(&self) -> &[u8] {
        self.group.group_id().as_slice()
    }

    /// This device's identity.
    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    /// This device's leaf index.
    pub fn own_leaf(&self) -> u32 {
        self.group.own_leaf_index().u32()
    }

    /// False once this device was removed.
    pub fn is_active(&self) -> bool {
        self.group.is_active()
    }

    /// Every leaf with a Parla identity, by leaf index. A leaf whose credential is not a
    /// Parla identity cannot be added by this crate; it is skipped here and shows as an
    /// unknown device only through [`crate::committer::roster_check`] callers that also
    /// compare counts.
    pub fn roster(&self) -> Vec<RosterLeaf> {
        let mut out: Vec<RosterLeaf> = self
            .group
            .members()
            .filter_map(|m| {
                Some(RosterLeaf {
                    leaf: m.index.u32(),
                    identity: identity_of(&m.credential).ok()?,
                    signature_key: m.signature_key,
                })
            })
            .collect();
        out.sort_by_key(|l| l.leaf);
        out
    }

    /// The leaves whose credential is not a Parla identity, as `(leaf, signature key)`.
    /// [`CallGroup::roster`] skips them; a member device can commit such an add, so a
    /// caller that checks the roster must treat each as an unknown device.
    pub fn foreign_leaves(&self) -> Vec<(u32, Vec<u8>)> {
        let mut out: Vec<(u32, Vec<u8>)> = self
            .group
            .members()
            .filter(|m| identity_of(&m.credential).is_err())
            .map(|m| (m.index.u32(), m.signature_key))
            .collect();
        out.sort_by_key(|l| l.0);
        out
    }

    /// True when a leaf of the group was made from the key package `bytes` (its leaf
    /// encryption key is in the tree): the package has been added. A device's leaf key
    /// changes with its own commits, so ask right after each epoch change.
    pub fn contains_key_package(&self, bytes: &[u8]) -> Result<bool, MlsError> {
        let kp = parse_key_package(&self.provider, bytes)?;
        let key = kp.leaf_node().encryption_key();
        Ok(self
            .group
            .members()
            .any(|m| openmls::treesync::EncryptionKey::from(m.encryption_key) == *key))
    }

    /// Number of leaves in the tree, including any without a Parla identity.
    pub fn member_count(&self) -> usize {
        self.group.members().count()
    }

    /// The epoch's SFrame base key, `MLS-Exporter("SFrame 1.0 Base Key", "", Nk)`.
    pub fn base_key(&self) -> Result<Zeroizing<Vec<u8>>, MlsError> {
        if !self.group.is_active() {
            return Err(MlsError::Inactive);
        }
        self.group
            .export_secret(
                self.provider.crypto(),
                SFRAME_EXPORTER_LABEL,
                &[],
                SFRAME_SUITE.key_len(),
            )
            // The export zeroises itself on drop; the copy is zeroised by its own wrapper.
            .map(|secret| Zeroizing::new(secret.as_ref().to_vec()))
            .map_err(lib)
    }

    /// The epoch authenticator (RFC 9420 section 8.7).
    pub fn epoch_authenticator(&self) -> Vec<u8> {
        self.group.epoch_authenticator().as_slice().to_vec()
    }

    /// The safety code of the current epoch (design doc section 7.4).
    pub fn safety_code(&self) -> SafetyCode {
        // The authenticator is a hash output (32 bytes for suite 0x0001), never short.
        safety_code(self.group.epoch_authenticator().as_slice())
            .expect("epoch authenticator is at least 5 bytes")
    }

    /// The media keys of the current epoch: this device's senders and every other
    /// member's receive keys.
    pub fn epoch_keys(&self) -> Result<EpochKeys, MlsError> {
        let base_key = self.base_key()?;
        let leaves = self
            .roster()
            .into_iter()
            .map(|l| (l.leaf, l.identity.media_user_id()));
        EpochKeys::new(
            SFRAME_SUITE,
            self.epoch(),
            &base_key,
            self.own_leaf(),
            leaves,
        )
        .map_err(lib)
    }
}

impl std::fmt::Debug for CallGroup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CallGroup")
            .field("epoch", &self.epoch())
            .field("identity", &self.identity)
            .finish_non_exhaustive()
    }
}

fn parse_key_package(provider: &OpenMlsRustCrypto, bytes: &[u8]) -> Result<KeyPackage, MlsError> {
    let message = MlsMessageIn::tls_deserialize_exact(bytes).map_err(invalid)?;
    let MlsMessageBodyIn::KeyPackage(kp) = message.extract() else {
        return Err(MlsError::Invalid("not a key package".into()));
    };
    let kp = kp
        .validate(provider.crypto(), ProtocolVersion::Mls10)
        .map_err(invalid)?;
    if kp.ciphersuite() != MLS_CIPHERSUITE {
        return Err(MlsError::WrongGroup("cipher suite"));
    }
    Ok(kp)
}
