//! Native path selection. Apply results only to the initiating conversation or form.
use super::*;

impl Desk {
    pub(super) fn choose_root(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            self.notice = "请在当前运行结束后切换目录".into();
            return;
        }
        let selected = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选取工作区目录".into()),
        });
        cx.spawn_in(w, async move |weak, cx| {
            let picked = selected.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                match picked {
                    Ok(Ok(Some(paths))) if !paths.is_empty() && s.busy.is_none() => {
                        s.switch_root(paths[0].clone(), w, cx);
                    }
                    Ok(Err(e)) => s.notice = e.to_string(),
                    _ => {}
                }
                cx.notify()
            });
        })
        .detach();
    }

    pub(super) fn attach_paths(&mut self, paths: Vec<PathBuf>) -> Result<()> {
        let root = self.state.root.canonicalize()?;
        let mut refs = self.explorer.refs.clone();
        let mut picked = self.picked.clone();
        for path in paths {
            ensure!(path.is_file() && !path.is_symlink(), "请选择普通文件");
            let path = path.canonicalize()?;
            if let Ok(relative) = path.strip_prefix(&root) {
                let name = relative
                    .to_str()
                    .context("文件名编码无效")?
                    .replace('\\', "/");
                if !refs.contains(&name) {
                    refs.push(name)
                }
            } else if !picked.contains(&path) {
                picked.push(path);
            }
        }
        files::prepare_picked(&root, &refs, &picked, self.model().engine == Engine::Codex)?;
        self.explorer.refs = refs;
        self.picked = picked;
        Ok(())
    }

    pub(super) fn pick_files(&mut self, cx: &mut Context<Self>, w: &mut Window) {
        let source = (self.state.root.clone(), self.selected_id());
        let selected = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("添加文件".into()),
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = selected.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                match result {
                    Ok(Ok(Some(paths)))
                        if s.view == Page::Chat
                            && source == (s.state.root.clone(), s.selected_id()) =>
                    {
                        if let Err(e) = s.attach_paths(paths) {
                            s.notice = format!("{e:#}")
                        }
                        s.composer.update(cx, |v, cx| v.focus(w, cx));
                    }
                    Ok(Ok(Some(_))) => s.notice = "会话已切换，请重新选择文件".into(),
                    Ok(Err(e)) => s.notice = e.to_string(),
                    _ => {}
                }
                cx.notify()
            });
        })
        .detach();
    }

    pub(super) fn browse_field(
        &mut self,
        index: usize,
        directory: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((_, input)) = self.form.as_ref().and_then(|f| f.fields.get(index)) else {
            return;
        };
        let target = input.clone();
        let selected = cx.prompt_for_paths(PathPromptOptions {
            files: !directory,
            directories: directory,
            multiple: false,
            prompt: Some(
                if directory {
                    "选择文件夹"
                } else {
                    "选择文件"
                }
                .into(),
            ),
        });
        cx.spawn_in(w, async move |weak, cx| {
            let result = selected.await;
            let _ = weak.update_in(cx, |s, w, cx| {
                if !s
                    .form
                    .as_ref()
                    .and_then(|f| f.fields.get(index))
                    .is_some_and(|(_, v)| v == &target)
                {
                    return;
                }
                match result {
                    Ok(Ok(Some(paths))) if !paths.is_empty() => target.update(cx, |v, cx| {
                        v.set_value(paths[0].display().to_string(), w, cx)
                    }),
                    Ok(Err(e)) => s.notice = e.to_string(),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }
}
