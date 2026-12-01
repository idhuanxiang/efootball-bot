using System.IO;
using System.Text.Json;

namespace EfootballBot.Core.Config;

/// <summary>单个模块命名预设（序列化为 JSON 节点，与具体模块配置结构解耦）。</summary>
public sealed class ModulePreset
{
    public string Name { get; set; } = "";
    public JsonElement Payload { get; set; }
}

/// <summary>
/// 模块预设存储（data\presets.json，本地不上传）：
/// 按模块 id（ModuleIds.*）保存/读取/删除常用配置组合（如「夜间长挂」「只刷关键」）。
/// 原子写盘，文件损坏时忽略并重建，不影响主配置。
/// </summary>
public sealed class ModulePresetStore
{
    private readonly string _path;
    private Dictionary<string, List<ModulePreset>> _data = new(StringComparer.OrdinalIgnoreCase);

    public ModulePresetStore(string path)
    {
        _path = path;
        LoadFromDisk();
    }

    private void LoadFromDisk()
    {
        try
        {
            if (!File.Exists(_path)) return;
            var parsed = JsonSerializer.Deserialize<Dictionary<string, List<ModulePreset>>>(File.ReadAllText(_path));
            if (parsed is not null)
                _data = new Dictionary<string, List<ModulePreset>>(parsed, StringComparer.OrdinalIgnoreCase);
        }
        catch
        {
            _data = new(StringComparer.OrdinalIgnoreCase);
        }
    }

    public IReadOnlyList<string> ListNames(string moduleId)
    {
        if (string.IsNullOrWhiteSpace(moduleId) || !_data.TryGetValue(moduleId, out var list))
            return Array.Empty<string>();
        return list.Select(x => x.Name).ToArray();
    }

    public void Save<T>(string moduleId, string name, T config)
    {
        if (string.IsNullOrWhiteSpace(moduleId) || string.IsNullOrWhiteSpace(name)) return;
        name = name.Trim();
        var elem = JsonSerializer.SerializeToElement(config);
        if (!_data.TryGetValue(moduleId, out var list))
        {
            list = new List<ModulePreset>();
            _data[moduleId] = list;
        }
        int idx = list.FindIndex(x => string.Equals(x.Name, name, StringComparison.OrdinalIgnoreCase));
        var entry = new ModulePreset { Name = name, Payload = elem };
        if (idx >= 0) list[idx] = entry;
        else list.Add(entry);
        Flush();
    }

    public T? Load<T>(string moduleId, string name)
    {
        if (string.IsNullOrWhiteSpace(moduleId) || string.IsNullOrWhiteSpace(name)) return default;
        if (!_data.TryGetValue(moduleId, out var list)) return default;
        var hit = list.FirstOrDefault(x => string.Equals(x.Name, name.Trim(), StringComparison.OrdinalIgnoreCase));
        if (hit is null) return default;
        try { return hit.Payload.Deserialize<T>(); }
        catch { return default; }
    }

    public bool Delete(string moduleId, string name)
    {
        if (string.IsNullOrWhiteSpace(moduleId) || string.IsNullOrWhiteSpace(name)) return false;
        if (!_data.TryGetValue(moduleId, out var list)) return false;
        int removed = list.RemoveAll(x => string.Equals(x.Name, name.Trim(), StringComparison.OrdinalIgnoreCase));
        if (removed == 0) return false;
        Flush();
        return true;
    }

    private void Flush()
    {
        try
        {
            string? dir = Path.GetDirectoryName(_path);
            if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
            string tmp = _path + ".tmp";
            File.WriteAllText(tmp, JsonSerializer.Serialize(_data));
            File.Move(tmp, _path, overwrite: true);
        }
        catch { /* 写盘失败不影响挂机 */ }
    }
}
