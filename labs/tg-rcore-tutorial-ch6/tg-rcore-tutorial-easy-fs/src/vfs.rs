use super::{
    block_cache_sync_all, get_block_cache, BlockDevice, DirEntry, DiskInode, DiskInodeType,
    EasyFileSystem, DIRENT_SZ,
};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use spin::{Mutex, MutexGuard};
/// Virtual filesystem layer over easy-fs
pub struct Inode {
    block_id: usize,
    block_offset: usize,
    fs: Arc<Mutex<EasyFileSystem>>,
    block_device: Arc<dyn BlockDevice>,
    // 根目录不计入活动文件引用；普通文件由 find/create 注册。
    tracked_id: Option<u32>,
}

impl Inode {
    /// Create a vfs inode
    pub fn new(
        block_id: u32,
        block_offset: usize,
        fs: Arc<Mutex<EasyFileSystem>>,
        block_device: Arc<dyn BlockDevice>,
    ) -> Self {
        Self {
            block_id: block_id as usize,
            block_offset,
            fs,
            block_device,
            tracked_id: None,
        }
    }

    /// 在持有文件系统锁时创建并注册普通文件对象。
    fn tracked_inode(&self, fs: &mut EasyFileSystem, id: u32) -> Arc<Self> {
        let (block, offset) = fs.get_disk_inode_pos(id);
        fs.retain_inode(id);
        let mut inode = Self::new(block, offset, self.fs.clone(), self.block_device.clone());
        inode.tracked_id = Some(id);
        Arc::new(inode)
    }

    /// 单级目录文件名必须能装入 DirEntry，并保留结尾 NUL。
    fn valid_name(name: &str) -> bool {
        !name.is_empty() && name.len() <= 27 && !name.as_bytes().contains(&0)
    }

    /// Call a function over a disk inode to read it
    fn read_disk_inode<V>(&self, f: impl FnOnce(&DiskInode) -> V) -> V {
        get_block_cache(self.block_id, Arc::clone(&self.block_device))
            .lock()
            .read(self.block_offset, f)
    }

    /// Call a function over a disk inode to modify it
    fn modify_disk_inode<V>(&self, f: impl FnOnce(&mut DiskInode) -> V) -> V {
        get_block_cache(self.block_id, Arc::clone(&self.block_device))
            .lock()
            .modify(self.block_offset, f)
    }

    /// Find inode under a disk inode by name
    fn find_inode_id(&self, name: &str, disk_inode: &DiskInode) -> Option<u32> {
        // assert it is a directory
        assert!(disk_inode.is_dir());
        let file_count = (disk_inode.size as usize) / DIRENT_SZ;
        let mut dirent = DirEntry::empty();
        for i in 0..file_count {
            assert_eq!(
                disk_inode.read_at(DIRENT_SZ * i, dirent.as_bytes_mut(), &self.block_device,),
                DIRENT_SZ,
            );
            if !dirent.name().is_empty() && dirent.name() == name {
                return Some(dirent.inode_number());
            }
        }
        None
    }

    /// Return the inode number, directory flag and link count.
    pub fn stat(&self) -> (u64, bool, u32) {
        let fs = self.fs.lock();

        // 根据 inode 所在磁盘块及块内偏移计算编号
        let (first_block, _) = fs.get_disk_inode_pos(0);
        let inode_size = core::mem::size_of::<DiskInode>();
        let inodes_per_block = crate::BLOCK_SZ / inode_size;

        let inode_id =
            (self.block_id - first_block as usize)
                * inodes_per_block
                + self.block_offset / inode_size;

        // 读取磁盘 inode 中的文件类型及链接计数
        self.read_disk_inode(|inode| {
            (inode_id as u64, inode.is_dir(), inode.nlink)
        })
    }

    /// Find inode under current inode by name
    pub fn find(&self, name: &str) -> Option<Arc<Inode>> {
        if !Self::valid_name(name) {
            return None;
        }
        let mut fs = self.fs.lock();
        let id = self.read_disk_inode(|inode| self.find_inode_id(name, inode))?;
        Some(self.tracked_inode(&mut fs, id))
    }

    /// Increase the size of a disk inode
    fn increase_size(
        &self,
        new_size: u32,
        disk_inode: &mut DiskInode,
        fs: &mut MutexGuard<EasyFileSystem>,
    ) {
        if new_size < disk_inode.size {
            return;
        }
        // 先按“新增块数”批量申请数据块，再一次性扩容 inode。
        let blocks_needed = disk_inode.blocks_num_needed(new_size);
        let mut v: Vec<u32> = Vec::new();
        for _ in 0..blocks_needed {
            v.push(fs.alloc_data());
        }
        disk_inode.increase_size(new_size, v, &self.block_device);
    }

    /// 写入目录项，优先复用已删除的空目录槽位。
    fn insert_dirent(&self, fs: &mut MutexGuard<EasyFileSystem>, name: &str, id: u32) {
        self.modify_disk_inode(|root| {
            let count = root.size as usize / DIRENT_SZ;
            let mut entry = DirEntry::empty();
            let mut slot = count;
            for i in 0..count {
                assert_eq!(root.read_at(i * DIRENT_SZ, entry.as_bytes_mut(), &self.block_device), DIRENT_SZ);
                if entry.name().is_empty() {
                    slot = i;
                    break;
                }
            }
            if slot == count {
                self.increase_size(((count + 1) * DIRENT_SZ) as u32, root, fs);
            }
            let entry = DirEntry::new(name, id);
            assert_eq!(root.write_at(slot * DIRENT_SZ, entry.as_bytes(), &self.block_device), DIRENT_SZ);
        });
    }

    /// 创建普通文件，分配 inode 并写入目录项。
    pub fn create(&self, name: &str) -> Option<Arc<Inode>> {
        if !Self::valid_name(name) {
            return None;
        }
        let mut fs = self.fs.lock();
        if self.read_disk_inode(|root| self.find_inode_id(name, root)).is_some() {
            return None;
        }
        let id = fs.alloc_inode();
        let (block, offset) = fs.get_disk_inode_pos(id);
        get_block_cache(block as usize, self.block_device.clone())
            .lock().modify(offset, |inode: &mut DiskInode| {
                inode.initialize(DiskInodeType::File);
            });
        self.insert_dirent(&mut fs, name, id);
        block_cache_sync_all();
        Some(self.tracked_inode(&mut fs, id))
    }

    /// 创建硬链接：新目录项与原目录项共享 inode，不复制文件内容。
    pub fn link(&self, old: &str, new: &str) -> isize {
        if !Self::valid_name(old) || !Self::valid_name(new) || old == new {
            return -1;
        }
        let mut fs = self.fs.lock();
        let Some(id) = self.read_disk_inode(|root| {
            if self.find_inode_id(new, root).is_some() {
                None
            } else {
                self.find_inode_id(old, root)
            }
        }) else { return -1; };
        let (block, offset) = fs.get_disk_inode_pos(id);
        // 根目录与目标 inode 可能处于同一个磁盘块，不能嵌套持锁。
        let valid = get_block_cache(block as usize, self.block_device.clone())
            .lock().read(offset, |inode: &DiskInode| {
                inode.is_file() && inode.nlink > 0 && inode.nlink < u32::MAX
            });
        if !valid { return -1; }
        self.insert_dirent(&mut fs, new, id);
        get_block_cache(block as usize, self.block_device.clone())
            .lock().modify(offset, |inode: &mut DiskInode| inode.nlink += 1);
        block_cache_sync_all();
        0
    }

    /// 删除目录项并减少链接计数；最后一个活动引用释放后回收文件。
    pub fn unlink(&self, name: &str) -> isize {
        if !Self::valid_name(name) { return -1; }
        let mut fs = self.fs.lock();
        let Some(id) = self.read_disk_inode(|root| self.find_inode_id(name, root))
            else { return -1; };
        let (block, offset) = fs.get_disk_inode_pos(id);
        let valid = get_block_cache(block as usize, self.block_device.clone())
            .lock().read(offset, |inode: &DiskInode| inode.is_file() && inode.nlink > 0);
        if !valid { return -1; }
        let removed = self.modify_disk_inode(|root| {
            let count = root.size as usize / DIRENT_SZ;
            let mut entry = DirEntry::empty();
            for i in 0..count {
                assert_eq!(root.read_at(i * DIRENT_SZ, entry.as_bytes_mut(), &self.block_device), DIRENT_SZ);
                if entry.name() == name {
                    assert_eq!(root.write_at(i * DIRENT_SZ, DirEntry::empty().as_bytes(), &self.block_device), DIRENT_SZ);
                    return true;
                }
            }
            false
        });
        assert!(removed);
        let remaining = get_block_cache(block as usize, self.block_device.clone())
            .lock().modify(offset, |inode: &mut DiskInode| {
                inode.nlink -= 1;
                inode.nlink
            });
        if remaining == 0 && !fs.inode_is_live(id) {
            fs.reclaim_inode(id);
        }
        block_cache_sync_all();
        0
    }

    /// List inodes by id under current inode
    pub fn readdir(&self) -> Vec<String> {
        let _fs = self.fs.lock();
        self.read_disk_inode(|disk_inode| {
            let file_count = (disk_inode.size as usize) / DIRENT_SZ;
            let mut v: Vec<String> = Vec::new();
            for i in 0..file_count {
                let mut dirent = DirEntry::empty();
                assert_eq!(
                    disk_inode.read_at(i * DIRENT_SZ, dirent.as_bytes_mut(), &self.block_device,),
                    DIRENT_SZ,
                );
                if !dirent.name().is_empty() {
                    v.push(String::from(dirent.name()));
                }
            }
            v
        })
    }

    /// Read data from current inode
    pub fn read_at(&self, offset: usize, buf: &mut [u8]) -> usize {
        let _fs = self.fs.lock();
        self.read_disk_inode(|disk_inode| disk_inode.read_at(offset, buf, &self.block_device))
    }

    /// Write data to current inode
    pub fn write_at(&self, offset: usize, buf: &[u8]) -> usize {
        let mut fs = self.fs.lock();
        let size = self.modify_disk_inode(|disk_inode| {
            self.increase_size((offset + buf.len()) as u32, disk_inode, &mut fs);
            disk_inode.write_at(offset, buf, &self.block_device)
        });
        block_cache_sync_all();
        size
    }

    /// Clear the data in current inode
    pub fn clear(&self) {
        let mut fs = self.fs.lock();
        self.modify_disk_inode(|disk_inode| {
            let size = disk_inode.size;
            let data_blocks_dealloc = disk_inode.clear_size(&self.block_device);
            assert!(data_blocks_dealloc.len() == DiskInode::total_blocks(size) as usize);
            for data_block in data_blocks_dealloc.into_iter() {
                fs.dealloc_data(data_block);
            }
        });
        block_cache_sync_all();
    }
}

// Arc 的最后一个引用销毁时，才会执行对应 VFS 对象的 Drop。
impl Drop for Inode {
    fn drop(&mut self) {
        let Some(id) = self.tracked_id else { return; };
        let mut fs = self.fs.lock();
        if fs.release_inode(id) && self.read_disk_inode(|inode| inode.nlink == 0) {
            fs.reclaim_inode(id);
            block_cache_sync_all();
        }
    }
}
