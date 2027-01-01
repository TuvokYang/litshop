//! Host-neutral, bounded Language Server Protocol 3.17 subset for Litshop.
//! No process discovery, launch, installation, network, shell, or server-
//! initiated filesystem access. A native owner must independently approve
//! the actual server executable and workspace (language servers may run
//! project/plugin code). This module owns only stdio protocol state.
mod framing;
pub use framing::{read_frame,write_frame,decode_message,Message,RpcId,RpcResponseError,MAX_FRAME_BYTES,MAX_HEADER_BYTES};
