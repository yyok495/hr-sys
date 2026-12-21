-- 员工照片：一张员工最多一张现行照片（旧照片在换新时直接覆盖，见使用者 2026-12-20 的决定）。
-- 照片属于附件，不属于"员工/工资/社保记录"，因此按附件处理；但它放在同一个数据文件里，
-- 备份、恢复、随数据文件夹迁移都自动带上。
-- photo 存压缩后的原图（JPEG，最长边约 800px），thumb 存列表小图（JPEG，最长边 160px），
-- 都是字节，不含路径；文件名、拍摄信息不入库。
CREATE TABLE employee_photo (
    employee_id  INTEGER PRIMARY KEY REFERENCES employee (id),
    photo        BLOB NOT NULL,
    thumb        BLOB NOT NULL,
    updated_at   TEXT NOT NULL,
    updated_by   TEXT NOT NULL
);
