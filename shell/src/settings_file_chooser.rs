use super::{ImagePurpose, Message as Parent, SettingsApp};
use enzimos_shell::i18n::tr;
use enzui_widgets::file_chooser::{
    self, CancelReason, ChooserOptions, DbusBackend, FallbackBackend, FileFilter, FileRequest,
    FileResult, PendingRequest, PortalBackend, PortalOperation, PortalOutcome, PortalParent,
};
use iced::{Subscription, Task};

#[derive(Default)]
pub(super) struct State {
    backend: Option<FallbackBackend>,
    pending: Option<PendingRequest>,
    generation: u64,
    purpose: Purpose,
}
/// What the file being chosen is for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Purpose {
    #[default]
    Vpn,
    Plugin,
    SshKey,
    Model,
    ModelFolder,
    Phone,
    SearchFolder(bool),
    Image(ImagePurpose),
    Certificate(super::system_pages::CertificateFor),
}
impl Purpose {
    fn allowed_on(self, page: super::Page) -> bool {
        page == match self {
            Self::Vpn | Self::Certificate(_) => super::Page::Network,
            Self::Plugin => super::Page::Shell,
            Self::SshKey => super::Page::Remote,
            Self::Model | Self::ModelFolder => super::Page::Ai,
            Self::Phone => super::Page::Phone,
            Self::SearchFolder(_) => super::Page::Search,
            Self::Image(ImagePurpose::Avatar(_)) => super::Page::Users,
            Self::Image(ImagePurpose::Desktop) => super::Page::Appearance,
            Self::Image(ImagePurpose::Lock) => {
                return matches!(page, super::Page::Appearance | super::Page::DateTime);
            }
        }
    }
}
#[derive(Clone, Debug)]
pub(super) enum Message {
    OpenVpn,
    OpenPlugin,
    OpenSshKey,
    OpenModel,
    OpenModelFolder,
    OpenPhoneFiles,
    OpenSearchFolder(bool),
    OpenImage(ImagePurpose),
    OpenCertificate(super::system_pages::CertificateFor),
    Wake,
    Selected(u64, PortalOutcome<FileResult>),
    Fallback(u64, file_chooser::fallback::FallbackEvent),
}
impl State {
    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    fn cancel(&mut self, reason: CancelReason) {
        self.generation = self.generation.saturating_add(1);
        if let Some(mut pending) = self.pending.take() {
            pending.cancel_handle().cancel(reason);
            if let Some(backend) = self.backend.as_mut() {
                pending.settle(backend);
            }
        }
    }
    pub(super) fn subscription(&self) -> Subscription<Parent> {
        file_chooser::completion_subscription(
            self.generation,
            self.pending.as_ref(),
            self.backend
                .as_ref()
                .map(|backend| backend as &dyn PortalBackend),
        )
        .map(|_| Parent::FileChooser(Message::Wake))
    }
    pub(super) fn view<'a>(&'a self, page: iced::Element<'a, Parent>) -> iced::Element<'a, Parent> {
        match &self.backend {
            Some(backend) => {
                let generation = self.generation;
                backend.view(page, move |event| {
                    Parent::FileChooser(Message::Fallback(generation, event))
                })
            }
            None => page,
        }
    }
}
impl Drop for State {
    fn drop(&mut self) {
        self.cancel(CancelReason::ParentClosed);
    }
}
impl SettingsApp {
    pub(super) fn start_image_picker(&mut self, purpose: ImagePurpose) -> Task<Parent> {
        if self.wallpaper.busy || (!self.wallpaper.supported && purpose == ImagePurpose::Desktop) {
            return Task::none();
        }
        self.menu = None;
        self.file_chooser_message(Message::OpenImage(purpose))
    }

    pub(super) fn file_chooser_leave(&mut self) {
        self.file_chooser.cancel(CancelReason::Application);
    }
    pub(super) fn file_chooser_message(&mut self, message: Message) -> Task<Parent> {
        match message {
            Message::Fallback(generation, event) => {
                if generation != self.file_chooser.generation || self.closing {
                    return Task::none();
                }
                if let Some(backend) = self.file_chooser.backend.as_mut() {
                    let (answered, focus) = backend.handle(event);
                    return if answered {
                        Task::batch([focus, self.file_chooser_message(Message::Wake)])
                    } else {
                        focus
                    };
                }
            }
            Message::OpenVpn
            | Message::OpenPlugin
            | Message::OpenSshKey
            | Message::OpenModel
            | Message::OpenModelFolder
            | Message::OpenPhoneFiles
            | Message::OpenSearchFolder(_)
            | Message::OpenImage(_)
            | Message::OpenCertificate(_) => {
                let purpose = match message {
                    Message::OpenPlugin => Purpose::Plugin,
                    Message::OpenSshKey => Purpose::SshKey,
                    Message::OpenModel => Purpose::Model,
                    Message::OpenModelFolder => Purpose::ModelFolder,
                    Message::OpenPhoneFiles => Purpose::Phone,
                    Message::OpenSearchFolder(excluded) => Purpose::SearchFolder(excluded),
                    Message::OpenImage(image) => Purpose::Image(image),
                    Message::OpenCertificate(target) => Purpose::Certificate(target),
                    _ => Purpose::Vpn,
                };
                if self.closing
                    || !purpose.allowed_on(self.page)
                    || (matches!(purpose, Purpose::Vpn | Purpose::SshKey | Purpose::Certificate(_))
                        && !self.system_writes_allowed())
                    || self.file_chooser.pending.is_some()
                {
                    return Task::none();
                }
                if self.file_chooser.backend.is_none() {
                    let portal = DbusBackend::new()
                        .ok()
                        .map(|backend| Box::new(backend) as Box<dyn PortalBackend>);
                    self.file_chooser.backend = Some(FallbackBackend::new(portal));
                }
                let Some(backend) = self.file_chooser.backend.as_mut() else {
                    self.error = Some(tr("shell-file-chooser-unavailable").into());
                    return Task::none();
                };
                self.file_chooser.generation = self.file_chooser.generation.saturating_add(1);
                self.file_chooser.purpose = purpose;
                let options = if let Purpose::SearchFolder(excluded) = purpose {
                    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
                    let options = ChooserOptions::new().title(if excluded {
                        tr("shell-leave-out-a-folder")
                    } else {
                        tr("shell-add-a-folder")
                    });
                    match home {
                        Some(home) => options.current_folder(home),
                        None => options,
                    }
                } else if let Purpose::Image(image) = purpose {
                    let title = match image {
                        ImagePurpose::Desktop => tr("shell-choose-wallpaper-image"),
                        ImagePurpose::Lock => tr("shell-choose-login-background"),
                        ImagePurpose::Avatar(_) => tr("shell-choose-profile-picture"),
                    };
                    ChooserOptions::new()
                        .title(title)
                        .filter(FileFilter::extensions(
                            tr("shell-images"),
                            ["png", "jpg", "jpeg", "webp"],
                        ))
                } else if let Purpose::Certificate(target) = purpose {
                    use super::system_pages::CertificateFor;
                    use enzimos_shell::system_settings::WiredField;
                    let (title, extensions): (_, &[&str]) = match target {
                        CertificateFor::JoinFile(WiredField::PrivateKey)
                        | CertificateFor::Wired(WiredField::PrivateKey) => (
                            tr("shell-wired-choose-private-key"),
                            &["pem", "key", "p12", "pfx", "der"],
                        ),
                        CertificateFor::JoinFile(WiredField::ClientCert)
                        | CertificateFor::Wired(WiredField::ClientCert) => (
                            tr("shell-wired-choose-client-certificate"),
                            &["pem", "crt", "cer", "der", "p12", "pfx"],
                        ),
                        _ => (
                            tr("shell-choose-certificate-authority"),
                            &["pem", "crt", "cer", "der"],
                        ),
                    };
                    ChooserOptions::new().title(title).filter(FileFilter::extensions(
                        tr("shell-certificates"),
                        extensions.iter().copied(),
                    ))
                } else if purpose == Purpose::Phone {
                    ChooserOptions::new().title(tr("shell-phone-send-files"))
                } else if purpose == Purpose::Plugin {
                    ChooserOptions::new()
                        .title(tr("shell-review-package"))
                        .filter(FileFilter::extensions(
                            format!("{} (.enzplugin)", tr("shell-plugins")),
                            ["enzplugin"],
                        ))
                } else if purpose == Purpose::SshKey {
                    ChooserOptions::new()
                        .title(tr("shell-ssh-select-key-file"))
                        .filter(FileFilter::extensions(
                            format!("{} (.pub)", tr("shell-ssh-select-key-file")),
                            ["pub"],
                        ))
                } else if purpose == Purpose::ModelFolder {
                    ChooserOptions::new().title(tr("shell-model-import-speech-folder"))
                } else if purpose == Purpose::Model {
                    ChooserOptions::new().title(tr("shell-add-a-model")).filter(
                        FileFilter::extensions(
                            format!("{} (.gguf, .bin)", tr("shell-models-on-this-computer")),
                            ["gguf", "bin"],
                        ),
                    )
                } else {
                    ChooserOptions::new()
                        .title(tr("shell-import-a-vpn-profile"))
                        .filter(FileFilter::extensions(
                            "VPN (.conf, .ovpn, .pcf)",
                            ["conf", "ovpn", "pcf"],
                        ))
                };
                let operation = match purpose {
                    Purpose::Phone => PortalOperation::OpenMultiple,
                    Purpose::SearchFolder(_) | Purpose::ModelFolder => {
                        PortalOperation::OpenDirectory
                    }
                    _ => PortalOperation::OpenFile,
                };
                let request = FileRequest::new(operation, PortalParent::None).with_options(options);
                match request.start(backend, |_| true) {
                    Ok(pending) => self.file_chooser.pending = Some(pending),
                    Err(_) => self.error = Some(tr("shell-file-chooser-unavailable").into()),
                }
            }
            Message::Wake => {
                if let (Some(pending), Some(backend)) = (
                    self.file_chooser.pending.as_mut(),
                    self.file_chooser.backend.as_mut(),
                ) {
                    let generation = self.file_chooser.generation;
                    let task = file_chooser::pump(pending, backend, move |outcome| {
                        Parent::FileChooser(Message::Selected(generation, outcome))
                    });
                    if !pending.is_unsettled() {
                        self.file_chooser.pending = None;
                    }
                    return task;
                }
            }
            Message::Selected(generation, outcome) => {
                if generation != self.file_chooser.generation
                    || self.closing
                    || !self.file_chooser.purpose.allowed_on(self.page)
                {
                    return Task::none();
                }
                if let Some(error) = file_chooser::failure_text(&outcome) {
                    self.error = Some(error);
                    return Task::none();
                }
                match outcome {
                    PortalOutcome::Completed(result) => {
                        let paths = result.local_paths();
                        if self.file_chooser.purpose == Purpose::Phone {
                            return self.phone_message(
                                super::system_pages::phone_link::PhoneMessage::Files(paths),
                            );
                        }
                        if let [path] = paths.as_slice() {
                            match self.file_chooser.purpose {
                                Purpose::Plugin => {
                                    return self.plugin_settings_message(
                                        super::plugins_settings::Message::Review(path.clone()),
                                    );
                                }
                                Purpose::SshKey => return self.remote_key_file(path.clone()),
                                Purpose::Model | Purpose::ModelFolder => {
                                    return self.local_ai_add_model(path.clone());
                                }
                                Purpose::SearchFolder(excluded) => {
                                    let Some(path) = path.to_str() else {
                                        self.error =
                                            Some(tr("shell-file-chooser-local-file").into());
                                        return Task::none();
                                    };
                                    return self.search_settings_message(
                                        super::quick_search_settings::Message::Add(
                                            excluded,
                                            path.to_owned(),
                                        ),
                                    );
                                }
                                Purpose::Image(image) => {
                                    let Some(path) = path.to_str() else {
                                        self.error =
                                            Some(tr("shell-file-chooser-local-file").into());
                                        return Task::none();
                                    };
                                    if self.wallpaper.busy {
                                        return Task::none();
                                    }
                                    self.image_purpose = image;
                                    path.clone_into(&mut self.wallpaper.path);
                                    self.wallpaper.expected_digest = None;
                                    self.wallpaper.import_choice = None;
                                    return self.wallpaper_import();
                                }
                                Purpose::Certificate(target) => {
                                    let Some(path) = path.to_str() else {
                                        self.error =
                                            Some(tr("shell-file-chooser-local-file").into());
                                        return Task::none();
                                    };
                                    return self.system_message(
                                        super::system_pages::Message::CertificateSelected(
                                            target,
                                            path.into(),
                                        ),
                                    );
                                }
                                Purpose::Vpn | Purpose::Phone => {}
                            }
                            let Some(path) = path.to_str() else {
                                self.error = Some(tr("shell-file-chooser-local-file").into());
                                return Task::none();
                            };
                            return self.system_message(
                                super::system_pages::Message::VpnProfileSelected(path.into()),
                            );
                        }
                        self.error = Some(tr("shell-file-chooser-local-file").into());
                    }
                    PortalOutcome::Cancelled(_) => {}
                    _ => self.error = Some(tr("shell-file-chooser-unavailable").into()),
                }
            }
        }
        Task::none()
    }
}
